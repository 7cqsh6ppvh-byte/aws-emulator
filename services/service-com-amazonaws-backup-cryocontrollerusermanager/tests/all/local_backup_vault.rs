// SPDX-License-Identifier: CC0-1.0

//! The LOCAL backup vault — the vault that represents, in the Amazon Web
//! Services Cloud, the backup storage of one backup appliance — driven as real
//! HTTP through the router.
//!
//! The rules under test:
//!
//! * a local backup vault is a STORED resource of its own type: the create
//!   mints its ARN and creation instant, and every later read of it reports
//!   `VaultType` `LOCAL_BACKUP_VAULT`, the customer managed key it was created
//!   with ("a local backup vault must be encrypted with a customer managed KMS
//!   key", `CreateLocalBackupVault`'s model doc) and the appliance it was
//!   created against;
//! * `ApplianceArn` is a member of the appliance's vault alone: it "is returned
//!   only for local backup vaults" (model doc for
//!   `DescribeBackupVaultOutput$ApplianceArn`), so no other vault type reports
//!   it;
//! * "each backup appliance can have one local backup vault"
//!   (`CreateLocalBackupVault`'s model doc), so a create naming an appliance the
//!   account already holds a vault for is refused on that member and stores
//!   nothing, while another appliance gets its own vault;
//! * a repeat create of the stored name replays the stored vault only when it
//!   repeats the `CreatorRequestId` and the creation parameters; any other
//!   repeat is `AlreadyExistsException`;
//! * a member this service names a resource by ARN with is refused when its
//!   value is not one, and nothing is stored;
//! * the file-level error reports of a vault's notification configuration are
//!   "supported only for local backup vaults" (model doc for
//!   `PutBackupVaultNotificationsInput$ReportsInS3`): a local vault stores the
//!   block and the read reports it, and a vault of any other type is refused the
//!   member and keeps the configuration it had;
//! * a plan rule reports the `LocalBackupConfiguration` it was created with,
//!   which is a member of the stored plan document.
//!
//! The request harness (`router`, `call`, `call_reported`, `error_code`) is the
//! one `vault_and_backup_job.rs` exposes to this test binary, so there is ONE
//! wire path for the service's suites.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::vault_and_backup_job::{
    call, call_reported, create_vault, error_code, router, string_at, vault_arn, ACCOUNT, REGION,
};

/// `VaultType` of the vault this suite creates (model enum `VaultType`).
const LOCAL_BACKUP_VAULT: &str = "LOCAL_BACKUP_VAULT";

/// `EncryptionKeyType` of a key the caller supplied, which a local backup vault
/// always has (model enum `EncryptionKeyType`).
const CUSTOMER_MANAGED_KMS_KEY: &str = "CUSTOMER_MANAGED_KMS_KEY";

/// `Code` this service puts on a member whose value it cannot accept
/// (`crate::state`'s `ERROR_CODE_INVALID_PARAMETER_VALUE`).
const INVALID_PARAMETER_VALUE: &str = "INVALID_PARAMETER_VALUE";

/// `Code` and sentence a create naming a vault that already exists is refused
/// with (`crate::state`'s `ERROR_CODE_VAULT_ALREADY_EXISTS` /
/// `MESSAGE_VAULT_ALREADY_EXISTS`).
const VAULT_ALREADY_EXISTS_CODE: &str = "ERROR_1101";
const VAULT_ALREADY_EXISTS_MESSAGE: &str = "Backup vault with the same name already exists";

/// A KMS key ARN of this account in this Region, as the member's model doc spells
/// the form.
fn key_arn(id: &str) -> String {
    format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/{id}")
}

/// A backup appliance's ARN. The appliance is registered outside this service,
/// so the only thing this service reads of the value is that it IS an ARN.
fn appliance_arn(name: &str) -> String {
    format!("arn:aws:backup-gateway:{REGION}:{ACCOUNT}:appliance/{name}")
}

/// `PUT /local-backup-vaults/{BackupVaultName}` — `CreateLocalBackupVault`'s
/// HTTP binding.
async fn create_local_vault(
    router: &MultiServiceRouter,
    name: &str,
    body: &Value,
) -> (u16, String, Value) {
    call_reported(
        router,
        "PUT",
        &format!("/local-backup-vaults/{name}"),
        Some(&body.to_string()),
    )
    .await
}

/// `GET /backup-vaults/{BackupVaultName}` — `DescribeBackupVault`'s binding.
async fn describe_vault(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(router, "GET", &format!("/backup-vaults/{name}"), None).await
}

/// The entry `ListBackupVaults` pages for `name`, or `None` when the account's
/// page holds no vault of that name.
async fn listed_vault(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, listed) = call(router, "GET", "/backup-vaults", None).await;
    assert_eq!(status, 200, "ListBackupVaults expected 200, got {listed:?}");
    listed["BackupVaultList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|entry| string_at(entry, "BackupVaultName") == name)
}

/// `PUT /backup-vaults/{name}/notification-configuration` —
/// `PutBackupVaultNotifications`'s binding.
async fn put_notifications(
    router: &MultiServiceRouter,
    name: &str,
    body: &Value,
) -> (u16, String, Value) {
    call_reported(
        router,
        "PUT",
        &format!("/backup-vaults/{name}/notification-configuration"),
        Some(&body.to_string()),
    )
    .await
}

/// `GET /backup-vaults/{name}/notification-configuration` —
/// `GetBackupVaultNotifications`'s binding.
async fn get_notifications(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/backup-vaults/{name}/notification-configuration"),
        None,
    )
    .await
}

/// A topic for a vault's events.
fn topic_arn(name: &str) -> String {
    format!("arn:aws:sns:{REGION}:{ACCOUNT}:{name}")
}

/// One create of a local backup vault: the vault name, the appliance it is
/// created against, the key it is encrypted with and the rest of the body.
struct CreateRow {
    case: &'static str,
    name: &'static str,
    appliance: String,
    key: String,
    body: Value,
}

/// The creates the round-trip table walks. The rows differ in the appliance ARN's
/// form, the key, the vault name's length and alphabet, whether the create
/// carries tags and whether it carries an idempotency token — what "the create
/// stores the vault and every read reports it" generalises over.
fn create_rows() -> Vec<CreateRow> {
    vec![
        CreateRow {
            case: "the required members alone",
            name: "ap",
            appliance: appliance_arn("appliance-one"),
            key: key_arn("11111111-2222-3333-4444-555555555555"),
            body: Value::Null,
        },
        CreateRow {
            case: "a create carrying tags and a token",
            name: "local-vault-with-tags",
            appliance: appliance_arn("second/appliance"),
            key: key_arn("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            body: json!({
                "BackupVaultTags": {"team": "storage", "tier": "edge"},
                "CreatorRequestId": "local-create-1",
            }),
        },
        CreateRow {
            case: "a name spanning the alphabet the pattern admits",
            name: "A_name-With_0123456789",
            appliance: appliance_arn("appliance.three"),
            key: key_arn("00000000-0000-0000-0000-000000000001"),
            body: json!({"CreatorRequestId": "local-create-2"}),
        },
    ]
}

/// The body of a create row: the row's appliance and key, plus whatever else the
/// row states.
fn create_body(row: &CreateRow) -> Value {
    let mut body = json!({
        "ApplianceArn": row.appliance,
        "EncryptionKeyArn": row.key,
    });
    if let Some(extra) = row.body.as_object() {
        for (member, value) in extra {
            body[member] = value.clone();
        }
    }
    body
}

/// A created local backup vault is read back as its own type, carrying the
/// appliance it was created against and the key it is encrypted with — through
/// both reads of a vault, which answer from one projection.
#[tokio::test]
async fn a_created_local_vault_is_read_back_with_its_appliance() {
    for row in create_rows() {
        // One emulator per row, so a row sees only the vault it created.
        let router = router();
        let (status, errortype, created) =
            create_local_vault(&router, row.name, &create_body(&row)).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected CreateLocalBackupVault 200, got {status} {errortype} {created:?}",
            row.case
        );
        assert_eq!(
            (
                string_at(&created, "BackupVaultName"),
                string_at(&created, "BackupVaultArn"),
            ),
            (row.name.to_string(), vault_arn(REGION, row.name)),
            "case {:?}: expected the create to answer with the vault it minted, got {created:?}",
            row.case
        );
        assert!(
            created["CreationDate"].is_number(),
            "case {:?}: expected a CreationDate, got {created:?}",
            row.case
        );

        let (status, read) = describe_vault(&router, row.name).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected DescribeBackupVault 200, got {status} {read:?}",
            row.case
        );
        assert_eq!(
            (
                string_at(&read, "VaultType"),
                string_at(&read, "EncryptionKeyType"),
                string_at(&read, "EncryptionKeyArn"),
                string_at(&read, "ApplianceArn"),
            ),
            (
                LOCAL_BACKUP_VAULT.to_string(),
                CUSTOMER_MANAGED_KMS_KEY.to_string(),
                row.key.clone(),
                row.appliance.clone(),
            ),
            "case {:?}: expected the described vault to report its type, its key and its \
             appliance, got {read:?}",
            row.case
        );
        assert_eq!(
            read.get("CreationDate"),
            created.get("CreationDate"),
            "case {:?}: expected the described creation instant to be the created one, got \
             {read:?}",
            row.case
        );
        // The create's output models no `VaultState`, so the vault is reported in
        // no non-terminal state and the clock owes it no transition — as for a
        // standard vault, whose create models none either.
        assert!(
            read.get("VaultState").is_none(),
            "case {:?}: a vault reported in no state must report none, got {read:?}",
            row.case
        );

        let listed = listed_vault(&router, row.name).await.unwrap_or_else(|| {
            panic!(
                "case {:?}: expected ListBackupVaults to page the stored vault",
                row.case
            )
        });
        assert_eq!(
            (
                string_at(&listed, "VaultType"),
                string_at(&listed, "EncryptionKeyArn"),
                string_at(&listed, "ApplianceArn"),
            ),
            (
                LOCAL_BACKUP_VAULT.to_string(),
                row.key.clone(),
                row.appliance.clone(),
            ),
            "case {:?}: expected the listed vault to agree with the described one, got {listed:?}",
            row.case
        );
    }
}

/// `ApplianceArn` is reported for a local backup vault and for no other vault
/// type, through both reads of a vault.
#[tokio::test]
async fn only_a_local_vault_reports_an_appliance() {
    let router = router();
    let appliance = appliance_arn("shared-appliance");
    let (status, created) = create_vault(&router, "standard-vault", "{}").await;
    assert_eq!(
        status, 200,
        "setup: CreateBackupVault expected 200, got {status} {created:?}"
    );
    let (status, _, created) = call_reported(
        &router,
        "PUT",
        "/logically-air-gapped-backup-vaults/air-gapped-vault",
        Some(&json!({"MinRetentionDays": 7, "MaxRetentionDays": 30}).to_string()),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogicallyAirGappedBackupVault expected 200, got {status} {created:?}"
    );
    let (status, _, created) = create_local_vault(
        &router,
        "local-vault",
        &json!({
            "ApplianceArn": appliance,
            "EncryptionKeyArn": key_arn("22222222-3333-4444-5555-666666666666"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLocalBackupVault expected 200, got {status} {created:?}"
    );

    for (case, name, expected) in [
        ("a standard backup vault", "standard-vault", None),
        (
            "a logically air-gapped backup vault",
            "air-gapped-vault",
            None,
        ),
        ("the appliance's local vault", "local-vault", Some(appliance)),
    ] {
        let (status, read) = describe_vault(&router, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeBackupVault 200, got {status} {read:?}"
        );
        let described = read.get("ApplianceArn").and_then(Value::as_str);
        assert_eq!(
            described,
            expected.as_deref(),
            "case {case:?}: expected ApplianceArn {expected:?} on the described vault, got \
             {read:?}"
        );
        let listed = listed_vault(&router, name)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: expected the vault to be paged"));
        assert_eq!(
            listed.get("ApplianceArn").and_then(Value::as_str),
            expected.as_deref(),
            "case {case:?}: expected ApplianceArn {expected:?} on the listed vault, got {listed:?}"
        );
    }

    // The type is what a list filtered by it selects, so the local vault is the
    // one vault a page asked for that type holds.
    let (status, filtered) = call(
        &router,
        "GET",
        &format!("/backup-vaults?vaultType={LOCAL_BACKUP_VAULT}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a page filtered by vault type\": expected 200, got {status} {filtered:?}"
    );
    let names: Vec<String> = filtered["BackupVaultList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| string_at(entry, "BackupVaultName"))
        .collect();
    assert_eq!(
        names,
        vec!["local-vault".to_string()],
        "case \"a page filtered by vault type\": expected only the local vault, got {filtered:?}"
    );
}

/// An appliance has ONE local backup vault: a second create naming it is refused
/// on that member and stores nothing, while another appliance gets its own.
#[tokio::test]
async fn an_appliance_holds_one_local_vault() {
    let router = router();
    let appliance = appliance_arn("one-vault-appliance");
    let key = key_arn("33333333-4444-5555-6666-777777777777");
    let (status, _, created) = create_local_vault(
        &router,
        "first-local",
        &json!({"ApplianceArn": appliance, "EncryptionKeyArn": key}),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the appliance's first local vault expected 200, got {status} {created:?}"
    );

    // The same appliance under another vault name, and under another key: what
    // decides the refusal is the appliance, not the rest of the body.
    for (case, name, body) in [
        (
            "the same appliance under another name",
            "second-local",
            json!({"ApplianceArn": appliance, "EncryptionKeyArn": key}),
        ),
        (
            "the same appliance with another key and tags",
            "third-local",
            json!({
                "ApplianceArn": appliance,
                "EncryptionKeyArn": key_arn("44444444-5555-6666-7777-888888888888"),
                "BackupVaultTags": {"team": "storage"},
                "CreatorRequestId": "another-token",
            }),
        ),
    ] {
        let (status, errortype, refused) = create_local_vault(&router, name, &body).await;
        assert_eq!(
            (
                status,
                errortype.as_str(),
                error_code(&refused).as_str(),
                string_at(&refused, "Code").as_str(),
                string_at(&refused, "Context").as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                "InvalidParameterValueException",
                "InvalidParameterValueException",
                INVALID_PARAMETER_VALUE,
                "ApplianceArn",
                "Parameter ApplianceArn is invalid.",
            ),
            "case {case:?}: expected the refusal to name ApplianceArn, got {status} {refused:?}"
        );
        assert!(
            listed_vault(&router, name).await.is_none(),
            "case {case:?}: a refused create stores nothing, yet {name} is paged"
        );
    }

    // Non-vacuity: the refusal above is the appliance's, not the route's.
    let (status, _, created) = create_local_vault(
        &router,
        "other-local",
        &json!({
            "ApplianceArn": appliance_arn("another-appliance"),
            "EncryptionKeyArn": key,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"another appliance\": expected its own local vault to be created, got {status} \
         {created:?}"
    );
}

/// A repeat create of the stored name replays the stored vault only when it
/// repeats the token and the creation parameters; any other repeat is refused.
#[tokio::test]
async fn a_repeat_local_vault_create_replays_only_with_its_token() {
    let appliance = appliance_arn("replayed-appliance");
    let key = key_arn("55555555-6666-7777-8888-999999999999");
    let first = json!({
        "ApplianceArn": appliance,
        "EncryptionKeyArn": key,
        "CreatorRequestId": "replayed-token",
        "BackupVaultTags": {"team": "storage"},
    });

    // The repeats that are NOT a replay of the original request, each differing
    // from it in ONE member: a member stated differently, or left out
    // altogether (`Value::Null` below, which the body never carries).
    let refused_repeats = vec![
        ("no token at all", "CreatorRequestId", Value::Null),
        (
            "another token",
            "CreatorRequestId",
            json!("a-different-token"),
        ),
        (
            "the same token with another appliance",
            "ApplianceArn",
            json!(appliance_arn("other-appliance")),
        ),
        (
            "the same token with another key",
            "EncryptionKeyArn",
            json!(key_arn("66666666-7777-8888-9999-000000000000")),
        ),
        ("the same token with no tags", "BackupVaultTags", json!({})),
    ];
    for (case, member, value) in refused_repeats {
        let router = router();
        let (status, _, created) = create_local_vault(&router, "replayed", &first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: setup create expected 200, got {status} {created:?}"
        );
        let mut repeat = first.clone();
        let object = repeat.as_object_mut().expect("the create body is an object");
        if value.is_null() {
            object.remove(member);
        } else {
            object.insert(member.to_string(), value);
        }
        let (status, errortype, refused) = create_local_vault(&router, "replayed", &repeat).await;
        assert_eq!(
            (
                status,
                errortype.as_str(),
                string_at(&refused, "Code").as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                "AlreadyExistsException",
                VAULT_ALREADY_EXISTS_CODE,
                VAULT_ALREADY_EXISTS_MESSAGE,
            ),
            "case {case:?}: expected the already-exists refusal, got {status} {refused:?}"
        );
        // The refusal discloses nothing about the vault that is already there.
        for member in ["Arn", "CreatorRequestId"] {
            assert!(
                refused.get(member).is_none(),
                "case {case:?}: the refusal must not disclose {member}, got {refused:?}"
            );
        }
    }

    // The repeat that IS a replay: the same token and the same parameters answer
    // with the stored vault rather than a second one.
    let router = router();
    let (status, _, created) = create_local_vault(&router, "replayed", &first).await;
    assert_eq!(
        status, 200,
        "case \"the original create\": expected 200, got {status} {created:?}"
    );
    let (status, _, replayed) = create_local_vault(&router, "replayed", &first).await;
    assert_eq!(
        status, 200,
        "case \"the replayed create\": expected 200, got {status} {replayed:?}"
    );
    assert_eq!(
        replayed, created,
        "case \"the replayed create\": expected the stored vault, got {replayed:?}"
    );
}

/// A member this service names a resource by ARN with is refused when its value
/// is not one, and the vault is not stored.
#[tokio::test]
async fn a_member_that_is_not_an_arn_is_refused_and_stores_nothing() {
    let appliance = appliance_arn("well-formed-appliance");
    let key = key_arn("77777777-8888-9999-0000-111111111111");
    let cases = vec![
        ("an appliance that is no ARN at all", "ApplianceArn", "appliance-one"),
        ("an appliance named by an empty value", "ApplianceArn", ""),
        (
            "an appliance ARN missing its resource half",
            "ApplianceArn",
            "arn:aws:backup-gateway",
        ),
        ("a key that is no ARN at all", "EncryptionKeyArn", "my-key"),
        (
            "a key ARN missing its resource half",
            "EncryptionKeyArn",
            "arn:aws:kms:us-west-2",
        ),
    ];
    for (case, member, value) in cases {
        let router = router();
        let mut body = json!({"ApplianceArn": appliance, "EncryptionKeyArn": key});
        body[member] = json!(value);
        let (status, errortype, refused) = create_local_vault(&router, "refused-local", &body).await;
        let expected_message = format!("Parameter {member} is invalid.");
        assert_eq!(
            (
                status,
                errortype.as_str(),
                string_at(&refused, "Code").as_str(),
                string_at(&refused, "Context").as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                "InvalidParameterValueException",
                INVALID_PARAMETER_VALUE,
                member,
                expected_message.as_str(),
            ),
            "case {case:?}: expected the refusal to name {member}, got {status} {refused:?}"
        );
        assert!(
            listed_vault(&router, "refused-local").await.is_none(),
            "case {case:?}: a refused create stores nothing, yet the vault is paged"
        );
    }
}

/// One file-level error report configuration a notifications write states.
fn report_configurations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a bucket, a prefix and two resource types",
            json!({
                "BucketName": "local-backup-reports",
                "KeyPrefix": "reports/local/",
                "ExpectedBucketOwner": ACCOUNT,
                "ResourceTypes": ["EBS", "S3"],
            }),
        ),
        (
            "no prefix and one resource type",
            json!({
                "BucketName": "a.b-reports",
                "ExpectedBucketOwner": ACCOUNT,
                "ResourceTypes": ["EC2"],
            }),
        ),
    ]
}

/// A local backup vault stores the file-level error report configuration its
/// notifications write states, and the read reports it; a write that states none
/// leaves the vault reporting none.
#[tokio::test]
async fn a_local_vault_reports_the_file_level_report_configuration_it_was_given() {
    for (case, reports) in report_configurations() {
        let router = router();
        let (status, _, created) = create_local_vault(
            &router,
            "reporting-local",
            &json!({
                "ApplianceArn": appliance_arn("reporting-appliance"),
                "EncryptionKeyArn": key_arn("88888888-9999-0000-1111-222222222222"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: setup CreateLocalBackupVault expected 200, got {status} {created:?}"
        );

        let topic = topic_arn("local-vault-events");
        let events = json!(["BACKUP_JOB_STARTED", "LOG_BACKUP_CAPTURING"]);
        let (status, errortype, answered) = put_notifications(
            &router,
            "reporting-local",
            &json!({
                "SNSTopicArn": topic,
                "BackupVaultEvents": events,
                "ReportsInS3": reports,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutBackupVaultNotifications 200, got {status} {errortype} \
             {answered:?}"
        );

        let (status, read) = get_notifications(&router, "reporting-local").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetBackupVaultNotifications 200, got {status} {read:?}"
        );
        assert_eq!(
            (
                read.get("SNSTopicArn"),
                read.get("BackupVaultEvents"),
                read.get("ReportsInS3"),
            ),
            (Some(&json!(topic)), Some(&events), Some(&reports)),
            "case {case:?}: expected the stored configuration to read back, got {read:?}"
        );

        // A later write REPLACES the configuration, so one that states no reports
        // leaves the vault with none to report.
        let (status, errortype, answered) = put_notifications(
            &router,
            "reporting-local",
            &json!({"SNSTopicArn": topic, "BackupVaultEvents": events}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the replacing write to be served, got {status} {errortype} \
             {answered:?}"
        );
        let (status, read) = get_notifications(&router, "reporting-local").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetBackupVaultNotifications 200, got {status} {read:?}"
        );
        assert!(
            read.get("ReportsInS3").is_none(),
            "case {case:?}: a configuration stating no reports reports none, got {read:?}"
        );
    }
}

/// The file-level error reports are a LOCAL vault's member: a write that states
/// them for a vault of any other type is refused on that member, and that vault
/// keeps the configuration it had.
#[tokio::test]
async fn the_file_level_report_configuration_is_refused_for_a_vault_that_is_not_local() {
    let router = router();
    let (status, created) = create_vault(&router, "standard-vault", "{}").await;
    assert_eq!(
        status, 200,
        "setup: CreateBackupVault expected 200, got {status} {created:?}"
    );
    let (status, _, created) = call_reported(
        &router,
        "PUT",
        "/logically-air-gapped-backup-vaults/air-gapped-vault",
        Some(&json!({"MinRetentionDays": 7, "MaxRetentionDays": 30}).to_string()),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogicallyAirGappedBackupVault expected 200, got {status} {created:?}"
    );

    let topic = topic_arn("vault-events");
    let events = json!(["BACKUP_JOB_COMPLETED"]);
    let reports = json!({
        "BucketName": "local-backup-reports",
        "ExpectedBucketOwner": ACCOUNT,
        "ResourceTypes": ["EBS"],
    });
    for (case, name) in [
        ("a standard backup vault", "standard-vault"),
        ("a logically air-gapped backup vault", "air-gapped-vault"),
    ] {
        // The configuration this vault carries before the refused write.
        let (status, errortype, answered) = put_notifications(
            &router,
            name,
            &json!({"SNSTopicArn": topic, "BackupVaultEvents": events}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: setup PutBackupVaultNotifications expected 200, got {status} \
             {errortype} {answered:?}"
        );

        let (status, errortype, refused) = put_notifications(
            &router,
            name,
            &json!({
                "SNSTopicArn": topic_arn("other-events"),
                "BackupVaultEvents": ["BACKUP_JOB_FAILED"],
                "ReportsInS3": reports,
            }),
        )
        .await;
        assert_eq!(
            (
                status,
                errortype.as_str(),
                string_at(&refused, "Code").as_str(),
                string_at(&refused, "Context").as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                "InvalidParameterValueException",
                INVALID_PARAMETER_VALUE,
                "ReportsInS3",
                "Parameter ReportsInS3 is invalid.",
            ),
            "case {case:?}: expected the refusal to name ReportsInS3, got {status} {refused:?}"
        );

        let (status, read) = get_notifications(&router, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetBackupVaultNotifications 200, got {status} {read:?}"
        );
        assert_eq!(
            (
                read.get("SNSTopicArn"),
                read.get("BackupVaultEvents"),
                read.get("ReportsInS3"),
            ),
            (Some(&json!(topic)), Some(&events), None),
            "case {case:?}: a refused write leaves the configuration as it was, got {read:?}"
        );
    }
}

/// The `LocalBackupConfiguration` rows a plan's rules are created with. The rows
/// differ in which of the block's optional members are set and in which rule of
/// the plan carries one at all.
fn local_backup_configuration_rows() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the block's required member alone",
            json!([{
                "RuleName": "daily",
                "TargetBackupVaultName": "plan-vault",
                "LocalBackupConfiguration": {"DeleteAfterDays": 7},
            }]),
        ),
        (
            "every member of the block",
            json!([{
                "RuleName": "daily",
                "TargetBackupVaultName": "plan-vault",
                "LocalBackupConfiguration": {
                    "BackupToLocalVaultOnly": true,
                    "DeleteAfterDays": 35,
                    "DeleteAfterNextBackup": true,
                },
            }]),
        ),
        (
            "two rules, only one of them carrying the block",
            json!([
                {
                    "RuleName": "hourly",
                    "TargetBackupVaultName": "plan-vault",
                    "ScheduleExpression": "cron(0 * * * ? *)",
                },
                {
                    "RuleName": "daily",
                    "TargetBackupVaultName": "plan-vault",
                    "LocalBackupConfiguration": {
                        "BackupToLocalVaultOnly": false,
                        "DeleteAfterDays": 1,
                    },
                },
            ]),
        ),
    ]
}

/// A plan rule's `LocalBackupConfiguration` is part of the stored plan document,
/// so a read of the plan reports the block the create was given, member for
/// member, and a rule that carried none reports none.
#[tokio::test]
async fn a_plan_rule_reports_the_local_backup_configuration_it_was_created_with() {
    for (case, rules) in local_backup_configuration_rows() {
        let router = router();
        let (status, created) = call(
            &router,
            "PUT",
            "/backup/plans",
            Some(
                &json!({"BackupPlan": {"BackupPlanName": "local-plan", "Rules": rules}})
                    .to_string(),
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateBackupPlan 200, got {status} {created:?}"
        );
        let plan_id = string_at(&created, "BackupPlanId");

        let (status, read) = call(&router, "GET", &format!("/backup/plans/{plan_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetBackupPlan 200, got {status} {read:?}"
        );
        let read_rules = read["BackupPlan"]["Rules"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let sent_rules = rules.as_array().cloned().unwrap_or_default();
        assert_eq!(
            read_rules.len(),
            sent_rules.len(),
            "case {case:?}: expected {} rule(s) read back, got {read_rules:?}",
            sent_rules.len()
        );
        for (sent, got) in sent_rules.iter().zip(read_rules.iter()) {
            assert_eq!(
                got.get("LocalBackupConfiguration"),
                sent.get("LocalBackupConfiguration"),
                "case {case:?}: rule {:?} read back a different local backup configuration, got \
                 {got:?}",
                string_at(sent, "RuleName")
            );
        }
    }
}
