// SPDX-License-Identifier: CC0-1.0

//! What a backup records about the SERVER-SIDE ENCRYPTION of the table it was taken from:
//! `BackupDescription$SourceTableFeatureDetails$SSEDescription`.
//!
//! RULE: a backup records the features the source table had when it was taken, and its
//! encryption is one of them — "the description of the server-side encryption status on the
//! table when the backup was created"
//! (`smithy_query(query="shape", shape="SourceTableFeatureDetails")`, member `SSEDescription`)
//! — so every reader of a backup of a table encrypted with a KMS key reports that member with
//! the status the clock holds, the one modelled type `KMS` and the key ARN KMS resolved, which
//! is exactly what the source table's own description reports; a backup of a table encrypted
//! with the Amazon Web Services owned key records no such member, because that key has no
//! description of its own. The record is FROZEN: it keeps reporting the encryption of the
//! table the backup was taken from even once that table is gone.
//!
//! The rows are a TABLE spanning what the rule generalises over: the FORM the create named the
//! key by (key id, key ARN, alias name — the forms `SSESpecification$KMSMasterKeyId` states),
//! a table on the Amazon Web Services owned key, and the reader the record is read through
//! (`DescribeBackup`, and the `DeleteBackup` response, which is the last record a client keeps
//! of a backup).
//!
//! KMS is mounted beside DynamoDB over ONE shared engine, because the key ARN a table reports
//! is that service's answer — the same assembly `core/router` performs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator_with_kms, ok, ok_kms};

/// The alias the alias-named row encrypts its table under.
const ALIAS: &str = "alias/backup-source-key";

/// The one server-side encryption type the model offers (`smithy_query(query="shape",
/// shape="SSEType")`).
const SSE_TYPE_KMS: &str = "KMS";

/// How long a poll for a backup's `CREATING` -> `AVAILABLE` transition may take before this
/// suite calls it a hang: generous slack over the emulator's own transition span, since the
/// point of the bound is that the wait ENDS.
const AVAILABLE_DEADLINE: Duration = Duration::from_secs(10);

/// How long the poll below sleeps between `DescribeBackup` calls.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The `SSEDescription` a `BackupDescription`-bearing response records for its source table.
fn recorded_encryption(body: &Value) -> Value {
    body["BackupDescription"]["SourceTableFeatureDetails"]["SSEDescription"].clone()
}

/// Create one on-demand table, with the members `extra` adds, and wait it out to `ACTIVE`:
/// a backup is taken from a settled table.
async fn create_active_table(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    extra: Value,
) -> Value {
    let mut request = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "Id", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    ok(router, "CreateTable", request).await;
    describe_when_active(router, case, name).await
}

/// Poll `DescribeBackup` until the backup reports `AVAILABLE`, answering that description.
///
/// Every poll must answer 200 — a backup an accepted `CreateBackup` catalogued is never
/// missing — and a backup that never settles panics naming the last description rather than
/// hanging.
async fn backup_when_available(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let started = Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < AVAILABLE_DEADLINE {
        let (status, body) = call(router, "DescribeBackup", json!({"BackupArn": arn})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeBackup must resolve a backup the create accepted, got \
             {status} with {body}"
        );
        if body["BackupDescription"]["BackupDetails"]["BackupStatus"] == json!("AVAILABLE") {
            return body;
        }
        last = body;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the backup never reached AVAILABLE, last {last}")
}

/// Take a backup of `table` and answer the ARN it was catalogued under.
async fn backup_of(router: &MultiServiceRouter, case: &str, table: &str) -> String {
    let created = ok(
        router,
        "CreateBackup",
        json!({"TableName": table, "BackupName": format!("{table}-backup")}),
    )
    .await;
    let arn = created["BackupDetails"]["BackupArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateBackup mints a BackupArn, got {created}"
    );
    arn
}

#[tokio::test]
async fn a_backup_records_the_encryption_its_source_table_was_read_under() {
    let router = emulator_with_kms();
    let key = ok_kms(&router, "CreateKey", json!({})).await;
    let key_id = key["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let key_arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    ok_kms(
        &router,
        "CreateAlias",
        json!({"AliasName": ALIAS, "TargetKeyId": &key_id}),
    )
    .await;

    // The rows differ along the FORM the create named the key by, and along whether the table
    // is encrypted with a customer key at all.
    for (case, table, specification) in [
        (
            "the key named by its key id",
            "BackupSseById",
            json!({"Enabled": true, "SSEType": SSE_TYPE_KMS, "KMSMasterKeyId": &key_id}),
        ),
        (
            "the key named by its key ARN",
            "BackupSseByArn",
            json!({"Enabled": true, "SSEType": SSE_TYPE_KMS, "KMSMasterKeyId": &key_arn}),
        ),
        (
            "the key named by its alias",
            "BackupSseByAlias",
            json!({"Enabled": true, "SSEType": SSE_TYPE_KMS, "KMSMasterKeyId": ALIAS}),
        ),
        (
            "the Amazon Web Services owned key, which has no description",
            "BackupSseOwned",
            Value::Null,
        ),
    ] {
        let extra = if specification.is_null() {
            json!({})
        } else {
            json!({"SSESpecification": specification})
        };
        let described = create_active_table(&router, case, table, extra).await;
        let on_the_table = described["SSEDescription"].clone();
        let arn = backup_of(&router, case, table).await;
        let available = backup_when_available(&router, case, &arn).await;
        let recorded = recorded_encryption(&available);

        // What the backup records is what the source table's own description reports: one
        // encryption posture, read through two surfaces.
        assert_eq!(
            recorded, on_the_table,
            "case {case:?}: expected the backup to record the table's own SSEDescription \
             {on_the_table}, got {recorded}"
        );
        if specification.is_null() {
            assert!(
                recorded.is_null(),
                "case {case:?}: a table on the owned key has no encryption description to \
                 record, got {recorded}"
            );
        } else {
            assert_eq!(
                (
                    recorded["Status"].clone(),
                    recorded["SSEType"].clone(),
                    recorded["KMSMasterKeyArn"].clone(),
                ),
                (
                    json!("ENABLED"),
                    json!(SSE_TYPE_KMS),
                    json!(key_arn.clone()),
                ),
                "case {case:?}: expected the settled KMS record naming the resolved key, got \
                 {recorded}"
            );
        }

        // The delete response is the last record a client keeps of the backup, and it states
        // the same encryption the reader did.
        let deleted = ok(&router, "DeleteBackup", json!({"BackupArn": &arn})).await;
        assert_eq!(
            recorded_encryption(&deleted),
            recorded,
            "case {case:?}: expected the delete response to repeat the recorded encryption, got \
             {deleted}"
        );
    }
}

#[tokio::test]
async fn the_recorded_encryption_outlives_the_table_the_backup_was_taken_from() {
    let router = emulator_with_kms();
    let key = ok_kms(&router, "CreateKey", json!({})).await;
    let key_arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let case = "the record outlives its table";
    create_active_table(
        &router,
        case,
        "BackupSseFrozen",
        json!({"SSESpecification": {"Enabled": true, "KMSMasterKeyId": &key_arn}}),
    )
    .await;
    let arn = backup_of(&router, case, "BackupSseFrozen").await;
    let available = backup_when_available(&router, case, &arn).await;
    ok(
        &router,
        "DeleteTable",
        json!({"TableName": "BackupSseFrozen"}),
    )
    .await;

    // The source table is on its way out, and the backup still answers for the encryption it
    // was taken under: the record is the backup's own, not a read of the live table.
    let after = backup_when_available(&router, case, &arn).await;
    assert_eq!(
        recorded_encryption(&after),
        recorded_encryption(&available),
        "case {case:?}: expected the recorded encryption to survive the table, got {after}"
    );
    assert_eq!(
        (
            recorded_encryption(&after)["Status"].clone(),
            recorded_encryption(&after)["SSEType"].clone(),
        ),
        (json!("ENABLED"), json!(SSE_TYPE_KMS)),
        "case {case:?}: expected the frozen record to stay ENABLED under KMS, got {after}"
    );
}
