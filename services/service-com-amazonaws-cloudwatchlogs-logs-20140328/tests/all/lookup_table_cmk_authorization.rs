// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the gate a customer managed key's KEY POLICY puts on creating and
//! re-keying a LOOKUP TABLE.
//!
//! The rule under test: **a lookup table may name a `kmsKeyId` only when that KEY's own key
//! policy lets CloudWatch Logs use the key for THAT table — the grant is scoped by the
//! encryption-context key CloudWatch Logs passes the encrypted resource's ARN in — and a
//! create or re-key the policy does not cover is refused with `AccessDeniedException` and
//! `Insufficient permissions to use KMS key '<key>'`, leaving nothing created or changed.**
//!
//! It is the same rule `tests/all/cmk_key_policy_scope.rs` pins for a log group and the
//! account's query results, read for the resource a lookup table is: using a key is a KMS
//! operation, so what decides whether CloudWatch Logs MAY encrypt this table's data under it
//! is the key's own policy. Only the WORDING differs, because these operations report the
//! permission that is missing rather than the resource the key cannot be used with.
//!
//! CloudWatch Logs and KMS are mounted on ONE shared engine — the same assembly `core/router`
//! performs — so the policy the gate reads is one KMS itself holds, and a call that is accepted
//! or refused here is decided by a document no part of this suite handed to CloudWatch Logs.
//!
//! The rows span the classes the rule generalises over: which resource the policy names,
//! whether it names it exactly or by a wildcard, whether it names ANOTHER table, whether it
//! grants the global or the Regional service principal, and whether it grants CloudWatch Logs
//! anything at all. Each row is driven through both operations that take a `kmsKeyId` for a
//! table — `CreateLookupTable` and `UpdateLookupTable` — and each is proved through the read
//! that reports the table back, `GetLookupTable`.

use serde_json::{json, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::lookup_table_arn;

use crate::cmk_key_policy_scope::{account_statement, key_policy, Emulator, REGION};

/// The error code a key policy that does not cover the table is refused with, which both
/// operations model ("You don't have sufficient permissions to perform this action").
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The error code a read of a table the account does not hold is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The table a row creates or re-keys, and the OTHER table a row's policy may be scoped to.
const TABLE: &str = "scoped_table";
const OTHER_TABLE: &str = "another_table";

/// The CSV content a table is created with, and the content an update replaces it by.
const ORIGINAL_BODY: &str = "user\nalice\n";
const REPLACEMENT_BODY: &str = "user\nbob\ncarol\n";

/// The whole refusal sentence: fixed text, and the key the request named as its only variable
/// part.
fn insufficient_permissions(kms_key_id: &str) -> String {
    format!("Insufficient permissions to use KMS key '{kms_key_id}'")
}

/// A key policy granting CloudWatch Logs the encryption operations only under the
/// encryption-context ARN `resource_arn`, which is how a key is confined to one resource.
fn scoped_to(resource_arn: &str) -> String {
    key_policy(
        "logs.amazonaws.com",
        Some(json!({"ArnEquals": {"kms:EncryptionContext:aws:logs:arn": resource_arn}})),
    )
}

/// One row of the table: a key policy, and whether it covers [`TABLE`].
struct Row {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The key policy the key is created with.
    policy: fn() -> String,
    /// Whether the policy lets CloudWatch Logs encrypt [`TABLE`] with the key.
    covers: bool,
}

/// The rows, in the order they are driven.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the policy names this very lookup table",
            policy: || scoped_to(&lookup_table_arn(REGION, TABLE)),
            covers: true,
        },
        Row {
            case: "the policy names another lookup table",
            policy: || scoped_to(&lookup_table_arn(REGION, OTHER_TABLE)),
            covers: false,
        },
        Row {
            case: "the policy names every resource of the account by wildcard",
            policy: || {
                key_policy(
                    "logs.amazonaws.com",
                    Some(json!({
                        "ArnLike": {
                            "kms:EncryptionContext:aws:logs:arn": lookup_table_arn(REGION, "*"),
                        }
                    })),
                )
            },
            covers: true,
        },
        Row {
            case: "the policy grants the Regional service principal unconditionally",
            policy: || key_policy(&format!("logs.{REGION}.amazonaws.com"), None),
            covers: true,
        },
        Row {
            case: "the policy grants CloudWatch Logs nothing",
            policy: || {
                json!({"Version": "2012-10-17", "Statement": [account_statement()]}).to_string()
            },
            covers: false,
        },
        Row {
            case: "the policy denies CloudWatch Logs explicitly",
            policy: || {
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        account_statement(),
                        {
                            "Effect": "Deny",
                            "Principal": {"Service": "logs.amazonaws.com"},
                            "Action": "kms:*",
                            "Resource": "*",
                        },
                    ],
                })
                .to_string()
            },
            covers: false,
        },
    ]
}

/// The table `TABLE` as `GetLookupTable` reports it, or `None` once the read answers that the
/// account holds no such table — asserted to be the refusal the service states for one.
async fn read_table(emulator: &Emulator, case: &str) -> Option<Value> {
    let (status, parsed) = emulator
        .logs(
            "GetLookupTable",
            &json!({"lookupTableArn": lookup_table_arn(REGION, TABLE)}),
        )
        .await;
    if status == 200 {
        return Some(parsed);
    }
    assert_eq!(
        crate::harness::error_code(&parsed),
        NOT_FOUND,
        "case {case:?}: expected {NOT_FOUND} for a table the account does not hold, got {status} \
         {parsed}"
    );
    let expected = format!(
        "Lookup table '{TABLE}' not found in account '{}'",
        ::engine::emulator_account_id()
    );
    assert_eq!(
        parsed.get("message").and_then(Value::as_str),
        Some(expected.as_str()),
        "case {case:?}: expected {expected:?}, got {parsed}"
    );
    None
}

/// One string member of a `GetLookupTable` answer, or `None` when it reports none.
fn member(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Assert that `parsed` is the refusal this rule states for `kms_key_id`, answered with
/// `status`.
fn assert_refused(case: &str, status: u16, parsed: &Value, kms_key_id: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected the call to be refused, got {status} {parsed}"
    );
    assert_eq!(
        crate::harness::error_code(parsed),
        ACCESS_DENIED,
        "case {case:?}: expected {ACCESS_DENIED}, got {parsed}"
    );
    let expected = insufficient_permissions(kms_key_id);
    assert_eq!(
        parsed.get("message").and_then(Value::as_str),
        Some(expected.as_str()),
        "case {case:?}: expected {expected:?}, got {parsed}"
    );
}

/// `CreateLookupTable` creates the table exactly when the key policy covers it, and a refused
/// create leaves the account holding no table of that name.
#[tokio::test]
async fn create_lookup_table_is_accepted_only_when_the_key_policy_covers_the_table() {
    for row in rows() {
        let emulator = Emulator::new();
        let case = row.case;
        let key = emulator.created_key(case, &(row.policy)()).await;

        let (status, parsed) = emulator
            .logs(
                "CreateLookupTable",
                &json!({
                    "lookupTableName": TABLE,
                    "tableBody": ORIGINAL_BODY,
                    "kmsKeyId": key,
                }),
            )
            .await;

        if row.covers {
            assert_eq!(
                status, 200,
                "case {case:?}: the key policy covers the table, got {status} {parsed}"
            );
            assert_eq!(
                parsed.get("lookupTableArn").and_then(Value::as_str),
                Some(lookup_table_arn(REGION, TABLE).as_str()),
                "case {case:?}: the create answers the ARN of the table it stored, got {parsed}"
            );
            let read = read_table(&emulator, case)
                .await
                .unwrap_or_else(|| panic!("case {case:?}: the created table is readable"));
            assert_eq!(
                member(&read, "kmsKeyId").as_deref(),
                Some(key.as_str()),
                "case {case:?}: the table reports the key it was created with, got {read}"
            );
            assert_eq!(
                member(&read, "tableBody").as_deref(),
                Some(ORIGINAL_BODY),
                "case {case:?}: the table reports the body it was created with, got {read}"
            );
            continue;
        }

        assert_refused(case, status, &parsed, &key);
        assert!(
            read_table(&emulator, case).await.is_none(),
            "case {case:?}: a refused create leaves no lookup table behind"
        );
    }
}

/// `UpdateLookupTable` re-keys the table exactly when the key policy covers it, and a refused
/// re-key leaves the table on the key and the rows it already had.
#[tokio::test]
async fn update_lookup_table_is_accepted_only_when_the_key_policy_covers_the_table() {
    for row in rows() {
        let emulator = Emulator::new();
        let case = row.case;

        // The table starts out under a key that IS scoped to it, so a refused re-key has
        // something to leave alone.
        let original_key = emulator
            .created_key(case, &scoped_to(&lookup_table_arn(REGION, TABLE)))
            .await;
        emulator
            .logs_ok(
                case,
                "CreateLookupTable",
                &json!({
                    "lookupTableName": TABLE,
                    "tableBody": ORIGINAL_BODY,
                    "kmsKeyId": original_key,
                }),
            )
            .await;

        let key = emulator.created_key(case, &(row.policy)()).await;
        let (status, parsed) = emulator
            .logs(
                "UpdateLookupTable",
                &json!({
                    "lookupTableArn": lookup_table_arn(REGION, TABLE),
                    "tableBody": REPLACEMENT_BODY,
                    "kmsKeyId": key,
                }),
            )
            .await;

        let read = read_table(&emulator, case)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the table the update named is still held"));

        if row.covers {
            assert_eq!(
                status, 200,
                "case {case:?}: the key policy covers the table, got {status} {parsed}"
            );
            assert_eq!(
                member(&read, "kmsKeyId").as_deref(),
                Some(key.as_str()),
                "case {case:?}: the table reports the key it was re-keyed to, got {read}"
            );
            assert_eq!(
                member(&read, "tableBody").as_deref(),
                Some(REPLACEMENT_BODY),
                "case {case:?}: the accepted update replaced the content, got {read}"
            );
            continue;
        }

        assert_refused(case, status, &parsed, &key);
        assert_eq!(
            member(&read, "kmsKeyId").as_deref(),
            Some(original_key.as_str()),
            "case {case:?}: a refused re-key leaves the table on the key it had, got {read}"
        );
        assert_eq!(
            member(&read, "tableBody").as_deref(),
            Some(ORIGINAL_BODY),
            "case {case:?}: a refused re-key leaves the table's rows as they were, got {read}"
        );
    }
}

/// The decision is the key POLICY's, read on every call: the identical call that was refused
/// succeeds once the key's own policy grants CloudWatch Logs that table, and the table the
/// policy DOES name is served by the same key all along.
#[tokio::test]
async fn the_same_call_succeeds_once_the_key_policy_grants_this_table() {
    let emulator = Emulator::new();
    let case = "a key scoped to another lookup table, then granted this one";
    let other_arn = lookup_table_arn(REGION, OTHER_TABLE);
    let key = emulator.created_key(case, &scoped_to(&other_arn)).await;

    // The table the policy DOES name is created with that very key.
    let created = emulator
        .logs_ok(
            case,
            "CreateLookupTable",
            &json!({
                "lookupTableName": OTHER_TABLE,
                "tableBody": ORIGINAL_BODY,
                "kmsKeyId": key,
            }),
        )
        .await;
    assert_eq!(
        created.get("lookupTableArn").and_then(Value::as_str),
        Some(other_arn.as_str()),
        "case {case:?}: the table the policy names is created with the key, got {created}"
    );

    // The other table, which the same policy does not name, is refused.
    let request = json!({
        "lookupTableName": TABLE,
        "tableBody": ORIGINAL_BODY,
        "kmsKeyId": key,
    });
    let (status, parsed) = emulator.logs("CreateLookupTable", &request).await;
    assert_refused(case, status, &parsed, &key);
    assert!(
        read_table(&emulator, case).await.is_none(),
        "case {case:?}: the refused table was not created"
    );

    // The key's owner grants CloudWatch Logs that table, through KMS's own API.
    let (status, parsed) = emulator
        .call(
            "kms",
            "TrentService",
            "PutKeyPolicy",
            &json!({
                "KeyId": key,
                // "The only valid name is default" (`PutKeyPolicyRequest$PolicyName`).
                "PolicyName": "default",
                "Policy": scoped_to(&lookup_table_arn(REGION, TABLE)),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutKeyPolicy must succeed, got {status} {parsed}"
    );

    // The identical call now succeeds, and the table reports the key it was created with.
    emulator
        .logs_ok(case, "CreateLookupTable", &request)
        .await;
    let read = read_table(&emulator, case)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the granted table is readable"));
    assert_eq!(
        member(&read, "kmsKeyId").as_deref(),
        Some(key.as_str()),
        "case {case:?}: the table reports the key the grant now covers, got {read}"
    );
}
