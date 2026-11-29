// SPDX-License-Identifier: CC0-1.0

//! What a VAULT-LOCK action SAYS when it refuses: the sentence of the immutable-lock
//! condition, and the sentence of the cooling-off span.
//!
//! The rules under test, each over a table rather than one request:
//!
//! * once the lock on a vault is immutable, each vault-lock action answers HTTP 400
//!   `InvalidRequestException` with its OWN fixed sentence — the PUT says the configuration
//!   cannot be updated, the DELETE that it cannot be deleted — and each sentence names no
//!   vault, no member and no value the request carried, so neither refusal can be told from
//!   the other's and neither discloses anything of the request. Both leave the stored
//!   retention bounds standing;
//! * a `ChangeableForDays` outside the span the model documents ("you must set
//!   ChangeableForDays to 3 or greater … the maximum value you can specify is 36,500 days")
//!   is refused with HTTP 400 `InvalidParameterValueException` carrying ONE fixed sentence
//!   that states the span in the service's own spelling and echoes nothing of the request,
//!   and stores no lock; a value ON either published end is accepted and the lock reads
//!   back.
//!
//! Every case drives real HTTP through the router; the harness is the shared one in
//! `vault_and_backup_job.rs`, and the air-gapped create (whose vault is immutable from
//! creation, so it needs no wait) is the one in `logically_air_gapped_vault.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::logically_air_gapped_vault::create_air_gapped;
use crate::vault_and_backup_job::{call, create_vault, error_code, name_of_length, router, string_at};

/// The sentence the PUT path states for an immutable lock: fixed text in full.
const IMMUTABLE_FOR_UPDATE: &str = "Backup vault Lock configuration is immutable and cannot be \
                                    updated";

/// The sentence the DELETE path states for the SAME condition — the action it names is the
/// only difference, which is what makes the two distinguishable.
const IMMUTABLE_FOR_DELETE: &str = "Backup vault Lock configuration is immutable and cannot be \
                                    deleted";

/// The one sentence the cooling-off span's rule class states: fixed text, with the span in
/// the service's own spelling (thousands separator, closing period) and nothing of the
/// request.
const CHANGEABLE_DAYS_MESSAGE: &str = "Backup vault Lock configuration changeable days must be \
                                       between 3 and 36,500.";

/// The ends of the span the model documents for `ChangeableForDays`: "you must set
/// ChangeableForDays to 3 or greater" and "the maximum value you can specify is 36,500 days"
/// (`smithy_query(query="doc",shape="PutBackupVaultLockConfigurationInput",
/// member="ChangeableForDays")`).
const MIN_CHANGEABLE_FOR_DAYS: i64 = 3;
const MAX_CHANGEABLE_FOR_DAYS: i64 = 36_500;

/// `PUT /backup-vaults/{BackupVaultName}/vault-lock`, as the model binds the put.
async fn put_lock(router: &MultiServiceRouter, vault: &str, body: &str) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/backup-vaults/{vault}/vault-lock"),
        Some(body),
    )
    .await
}

/// `DELETE /backup-vaults/{BackupVaultName}/vault-lock`, as the model binds the delete.
async fn delete_lock(router: &MultiServiceRouter, vault: &str) -> (u16, Value) {
    call(
        router,
        "DELETE",
        &format!("/backup-vaults/{vault}/vault-lock"),
        None,
    )
    .await
}

async fn describe(router: &MultiServiceRouter, vault: &str) -> (u16, Value) {
    call(router, "GET", &format!("/backup-vaults/{vault}"), None).await
}

/// One immutable vault: its name and the retention window it was created with. A logically
/// air-gapped vault's lock "admits no changeable window", so it is immutable from the
/// instant the create stored it — which is the state this rule is about.
struct Immutable {
    name: String,
    min_retention_days: i64,
    max_retention_days: i64,
}

/// The configurations a put may ask for, all inside every span the service publishes, so the
/// only thing refusing them is the immutability of the lock they address.
const LOCK_BODIES: &[(&str, &str)] = &[
    ("no members at all", "{}"),
    ("both retention bounds", r#"{"MinRetentionDays":1,"MaxRetentionDays":36500}"#),
    ("a minimum only", r#"{"MinRetentionDays":7}"#),
    (
        "bounds and a cooling-off span",
        r#"{"MinRetentionDays":7,"MaxRetentionDays":30,"ChangeableForDays":3}"#,
    ),
];

/// Each vault-lock action refuses an immutable lock with its OWN fixed sentence, and leaves
/// the stored configuration standing.
#[tokio::test]
async fn an_immutable_lock_is_refused_with_the_sentence_of_the_action_attempted() {
    let immutable = [
        Immutable {
            name: "immutable-vault".to_string(),
            min_retention_days: 10,
            max_retention_days: 100,
        },
        // Both ends of the `BackupVaultName` length bound, and both punctuation characters
        // it admits, so nothing about the refusal can depend on the name.
        Immutable {
            name: name_of_length(2),
            min_retention_days: 7,
            max_retention_days: 7,
        },
        Immutable {
            name: "MiXeD-Case_09".to_string(),
            min_retention_days: 7,
            max_retention_days: 36_500,
        },
    ];

    for vault in &immutable {
        let router = router();
        let created = create_air_gapped(
            &router,
            &vault.name,
            &json!({
                "MinRetentionDays": vault.min_retention_days,
                "MaxRetentionDays": vault.max_retention_days,
            })
            .to_string(),
        )
        .await;
        assert_eq!(
            created.0, 200,
            "setup {:?}: the air-gapped create must succeed, got {created:?}",
            vault.name
        );

        for (body_case, body) in LOCK_BODIES {
            let case = format!("PutBackupVaultLockConfiguration with {body_case} on {}", vault.name);
            let (status, refused) = put_lock(&router, &vault.name, body).await;
            assert_refusal(&case, status, &refused, "InvalidRequestException", IMMUTABLE_FOR_UPDATE);
            assert!(
                !string_at(&refused, "Message").contains(vault.name.as_str()),
                "case {case:?}: the refusal must not name the vault, got {refused:?}"
            );
        }

        let case = format!("DeleteBackupVaultLockConfiguration on {}", vault.name);
        let (status, refused) = delete_lock(&router, &vault.name).await;
        assert_refusal(&case, status, &refused, "InvalidRequestException", IMMUTABLE_FOR_DELETE);
        assert!(
            !string_at(&refused, "Message").contains(vault.name.as_str()),
            "case {case:?}: the refusal must not name the vault, got {refused:?}"
        );

        // Neither refusal touched the lock: the vault still reports the bounds the create
        // fixed, and still reports itself locked.
        let (status, described) = describe(&router, &vault.name).await;
        assert_eq!(
            (
                status,
                described.get("Locked").and_then(Value::as_bool),
                described.get("MinRetentionDays").and_then(Value::as_i64),
                described.get("MaxRetentionDays").and_then(Value::as_i64),
            ),
            (
                200,
                Some(true),
                Some(vault.min_retention_days),
                Some(vault.max_retention_days),
            ),
            "case {:?}: a refused vault-lock action must leave the stored lock standing, got \
             {described:?}",
            vault.name
        );
    }
}

/// The two paths' sentences differ: one answer cannot stand in for the other, which is what a
/// client branching on the wording relies on.
#[tokio::test]
async fn the_update_and_the_delete_refusal_are_different_sentences() {
    let router = router();
    let created = create_air_gapped(
        &router,
        "two-sentences",
        r#"{"MinRetentionDays":7,"MaxRetentionDays":365}"#,
    )
    .await;
    assert_eq!(
        created.0, 200,
        "setup: the air-gapped create must succeed, got {created:?}"
    );

    let (_, updated) = put_lock(&router, "two-sentences", r#"{"MinRetentionDays":7}"#).await;
    let (_, deleted) = delete_lock(&router, "two-sentences").await;
    let (update_message, delete_message) = (
        string_at(&updated, "Message"),
        string_at(&deleted, "Message"),
    );
    assert_ne!(
        update_message, delete_message,
        "case \"the pair\": the update and the delete refusal must say different things, got \
         {update_message:?} and {delete_message:?}"
    );
    assert_eq!(
        (update_message.as_str(), delete_message.as_str()),
        (IMMUTABLE_FOR_UPDATE, IMMUTABLE_FOR_DELETE),
        "case \"the pair\": each path must state its own sentence, got {updated:?} and \
         {deleted:?}"
    );
}

/// Every `ChangeableForDays` outside the published span is refused with the same fixed
/// sentence and stores no lock.
#[tokio::test]
async fn a_cooling_off_span_outside_the_published_one_is_refused_with_one_fixed_sentence() {
    // Each end of the span stepped one past, the value the recorded client sent, a negative
    // span and one far past the ceiling.
    let refused: Vec<(&str, i64)> = vec![
        ("one day below the shortest span", MIN_CHANGEABLE_FOR_DAYS - 1),
        ("a single day", 1),
        ("no span at all", 0),
        ("a negative span", -3),
        ("one day past the longest span", MAX_CHANGEABLE_FOR_DAYS + 1),
        ("far past the longest span", 1_000_000),
    ];

    let mut answers: Vec<(&str, u16, Value)> = Vec::new();
    for (case, days) in refused {
        let router = router();
        let created = create_vault(&router, "cooling-off-vault", "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let body = json!({
            "ChangeableForDays": days,
            "MinRetentionDays": 7,
            "MaxRetentionDays": 30,
        })
        .to_string();
        let (status, refusal) = put_lock(&router, "cooling-off-vault", &body).await;
        assert_refusal(
            case,
            status,
            &refusal,
            "InvalidParameterValueException",
            CHANGEABLE_DAYS_MESSAGE,
        );

        // Nothing was stored: the vault still reads back unlocked, with neither bound.
        let (_, described) = describe(&router, "cooling-off-vault").await;
        assert_eq!(
            described.get("Locked").and_then(Value::as_bool),
            Some(false),
            "case {case:?}: a refused configuration must store no lock, got {described:?}"
        );
        for member in ["MinRetentionDays", "MaxRetentionDays", "LockDate"] {
            assert!(
                described.get(member).is_none(),
                "case {case:?}: a refused configuration must leave {member} unset, got \
                 {described:?}"
            );
        }
        answers.push((case, status, refusal));
    }

    // One sentence for the whole class: no row's answer may differ from another's, which a
    // message built from the request could not satisfy.
    let (first_case, first_status, first_body) = &answers[0];
    for (case, status, body) in &answers[1..] {
        assert_eq!(
            (status, body),
            (first_status, first_body),
            "case {case:?}: every cooling-off refusal must answer what {first_case:?} \
             answered, got {status} {body:?}"
        );
    }
}

/// The positive control: a span ON either published end, and one inside, are accepted and the
/// lock reads back with a lock date.
#[tokio::test]
async fn a_cooling_off_span_inside_the_published_one_is_applied() {
    for (case, days) in [
        ("the shortest published span", MIN_CHANGEABLE_FOR_DAYS),
        ("the longest published span", MAX_CHANGEABLE_FOR_DAYS),
        ("a span inside the published one", 30),
    ] {
        let router = router();
        let created = create_vault(&router, "accepted-span-vault", "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let body = json!({ "ChangeableForDays": days, "MinRetentionDays": 7 }).to_string();
        let (status, applied) = put_lock(&router, "accepted-span-vault", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the configuration must be accepted, got {status} {applied:?}"
        );
        let (_, described) = describe(&router, "accepted-span-vault").await;
        assert_eq!(
            (
                described.get("Locked").and_then(Value::as_bool),
                described.get("LockDate").is_some(),
                described.get("MinRetentionDays").and_then(Value::as_i64),
            ),
            (Some(true), true, Some(7)),
            "case {case:?}: expected the lock stored with its lock date, got {described:?}"
        );
    }
}

/// Assert one refusal: the status, the wire error code and the sentence, which is fixed text
/// and so asserted verbatim.
fn assert_refusal(case: &str, status: u16, body: &Value, code: &str, sentence: &str) {
    assert_eq!(
        (status, error_code(body).as_str(), string_at(body, "Message").as_str()),
        (400, code, sentence),
        "case {case:?}: expected 400 {code} with the condition's own sentence, got {status} \
         {body:?}"
    );
}
