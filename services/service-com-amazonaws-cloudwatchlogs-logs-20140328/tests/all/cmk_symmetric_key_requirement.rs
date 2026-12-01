// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH KIND of customer managed key may encrypt CloudWatch Logs data.
//!
//! The rule under test: **a `kmsKeyId` CloudWatch Logs would encrypt a resource's data with
//! must name a symmetric ENCRYPTION key — one KMS reports with the encrypt/decrypt key usage
//! and the symmetric key spec — and a key KMS reports as performing any other cryptography is
//! refused, before anything is created or recorded, with `InvalidParameterException` and
//! `Invalid key usage specified, only encrypt/decrypt are supported.`**
//!
//! The model states it for the association: "CloudWatch Logs supports only symmetric KMS keys.
//! Do not associate an asymmetric KMS key with your log group or query results"
//! (`AssociateKmsKey`), and the reason is what the key is for — log data is sealed under a data
//! key the service asks the CMK to wrap, which only a symmetric encryption key does.
//!
//! CloudWatch Logs and KMS are mounted on ONE shared engine — the same assembly `core/router`
//! performs — so every key a row names is a key KMS itself minted, of the kind KMS itself
//! reports, and no part of this suite tells CloudWatch Logs anything about it. Every key
//! carries a policy that lets CloudWatch Logs use it, so the KEY POLICY gate (the subject of
//! `tests/all/cmk_key_policy_scope.rs`) decides no row here.
//!
//! The rows span the key kinds the rule generalises over — every combination of key spec and
//! key usage that is NOT a symmetric encryption key: an asymmetric key pair for encryption, one
//! for signing, one for deriving shared secrets, and a symmetric key that performs MACs rather
//! than encryption. Each row is driven through all three places a `kmsKeyId` binds log data to
//! a key: `CreateLogGroup`, `AssociateKmsKey` for a log group, and `AssociateKmsKey` for the
//! account's query results.

use serde_json::{json, Value};

use crate::cmk_key_policy_scope::{key_policy, Emulator, REGION};

/// The error code a `kmsKeyId` the service cannot encrypt with is refused with, as
/// `AssociateKmsKey` and `CreateLogGroup` document it.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The whole refusal sentence. Fixed text for the class, carrying nothing of the request.
const INVALID_KEY_USAGE: &str = "Invalid key usage specified, only encrypt/decrypt are supported.";

/// The ARN that names the account's stored query-insights results, the second target
/// `AssociateKmsKey$resourceIdentifier` takes ("arn:aws:logs:REGION:ACCOUNT_ID:query-result:*").
fn query_results_arn() -> String {
    ::engine::emulator_arn("logs", REGION, "query-result:*")
}

/// One row: a key of one kind KMS can mint, and whether log data may be encrypted with it.
struct Row {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// The `KeySpec` the key is minted with.
    key_spec: &'static str,
    /// The `KeyUsage` the key is minted with.
    key_usage: &'static str,
    /// Whether CloudWatch Logs may encrypt a resource's data with it.
    usable: bool,
}

/// The rows, in the order they are driven.
///
/// The specs and usages are the values the KMS model declares —
/// `smithy_query(query="shape",shape="KeySpec,KeyUsageType")` on
/// `services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json`
/// — so a row names a kind of key KMS really mints rather than a string this suite invented.
/// `RSA_2048` stands for the RSA family (`RSA_3072` and `RSA_4096` are the same kind of key: a
/// key pair), and the elliptic-curve, HMAC and SM2 rows are kinds no RSA row covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a symmetric encryption key",
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
            usable: true,
        },
        Row {
            case: "an RSA key pair for encryption and decryption",
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
            usable: false,
        },
        Row {
            case: "an RSA key pair for signing and verification",
            key_spec: "RSA_2048",
            key_usage: "SIGN_VERIFY",
            usable: false,
        },
        Row {
            case: "an elliptic curve key pair for signing and verification",
            key_spec: "ECC_NIST_P256",
            key_usage: "SIGN_VERIFY",
            usable: false,
        },
        Row {
            case: "an elliptic curve key pair for deriving shared secrets",
            key_spec: "ECC_NIST_P384",
            key_usage: "KEY_AGREEMENT",
            usable: false,
        },
        Row {
            case: "an SM2 key pair for encryption and decryption",
            key_spec: "SM2",
            key_usage: "ENCRYPT_DECRYPT",
            usable: false,
        },
        Row {
            case: "an HMAC key, which is symmetric but performs MACs",
            key_spec: "HMAC_256",
            key_usage: "GENERATE_VERIFY_MAC",
            usable: false,
        },
    ]
}

/// Mint one key of `key_spec` and `key_usage` through KMS's own API, under a policy that lets
/// CloudWatch Logs use it, and answer the ARN KMS minted.
async fn minted_key(
    emulator: &Emulator,
    case: &str,
    key_spec: &str,
    key_usage: &str,
) -> String {
    let (status, parsed) = emulator
        .call(
            "kms",
            "TrentService",
            "CreateKey",
            &json!({
                "Policy": key_policy("logs.amazonaws.com", None),
                "BypassPolicyLockoutSafetyCheck": true,
                "KeySpec": key_spec,
                "KeyUsage": key_usage,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateKey of a {key_spec}/{key_usage} key must succeed, got {status} \
         {parsed}"
    );
    parsed["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a created key carries an Arn, got {parsed}"))
        .to_string()
}

/// The one log group CloudWatch Logs reports under `name`, read back the way a client reads it.
async fn described_group(emulator: &Emulator, case: &str, name: &str) -> Option<Value> {
    let page = emulator
        .logs_ok(
            case,
            "DescribeLogGroups",
            &json!({"logGroupIdentifiers": [name]}),
        )
        .await;
    page["logGroups"]
        .as_array()
        .and_then(|groups| groups.first())
        .cloned()
}

/// The `kmsKeyId` CloudWatch Logs reports for `name`, or `None` when it reports none.
async fn reported_key(emulator: &Emulator, case: &str, name: &str) -> Option<String> {
    described_group(emulator, case, name).await.and_then(|group| {
        group
            .get("kmsKeyId")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
}

/// Assert that `parsed` is the refusal this rule states, answered with `status`.
fn assert_refused(case: &str, status: u16, parsed: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected the call to be refused, got {status} {parsed}"
    );
    assert_eq!(
        crate::harness::error_code(parsed),
        INVALID_PARAMETER,
        "case {case:?}: expected {INVALID_PARAMETER}, got {parsed}"
    );
    assert_eq!(
        parsed.get("message").and_then(Value::as_str),
        Some(INVALID_KEY_USAGE),
        "case {case:?}: expected {INVALID_KEY_USAGE:?}, got {parsed}"
    );
}

/// `CreateLogGroup` creates the group only under a symmetric encryption key, and a refused
/// create leaves no group behind.
#[tokio::test]
async fn create_log_group_takes_only_a_symmetric_encryption_key() {
    let emulator = Emulator::new();
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let key = minted_key(&emulator, case, row.key_spec, row.key_usage).await;
        let group = format!("key-kind/create-{index}");

        let (status, parsed) = emulator
            .logs(
                "CreateLogGroup",
                &json!({"logGroupName": group, "kmsKeyId": key}),
            )
            .await;

        if row.usable {
            assert_eq!(
                status, 200,
                "case {case:?}: a symmetric encryption key creates the group, got {status} \
                 {parsed}"
            );
            assert_eq!(
                reported_key(&emulator, case, &group).await.as_deref(),
                Some(key.as_str()),
                "case {case:?}: the group reports the key it was created with"
            );
            continue;
        }

        assert_refused(case, status, &parsed);
        assert!(
            described_group(&emulator, case, &group).await.is_none(),
            "case {case:?}: a refused create leaves no log group behind"
        );
    }
}

/// `AssociateKmsKey` records the key for a log group only when it is a symmetric encryption
/// key, and a refused association leaves the group's own `kmsKeyId` as it was — including the
/// symmetric key it already held.
#[tokio::test]
async fn associate_kms_key_takes_only_a_symmetric_encryption_key_for_a_log_group() {
    let emulator = Emulator::new();
    let symmetric = minted_key(&emulator, "setup", "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let key = minted_key(&emulator, case, row.key_spec, row.key_usage).await;
        let group = format!("key-kind/associate-{index}");
        emulator
            .logs_ok(case, "CreateLogGroup", &json!({"logGroupName": group}))
            .await;
        // The group already holds a key it CAN be encrypted under, so a refused association
        // has something to leave alone: "Associating a KMS key with a log group overrides any
        // existing associations" is exactly what must not happen here.
        emulator
            .logs_ok(
                case,
                "AssociateKmsKey",
                &json!({"logGroupName": group, "kmsKeyId": symmetric}),
            )
            .await;

        let (status, parsed) = emulator
            .logs(
                "AssociateKmsKey",
                &json!({"logGroupName": group, "kmsKeyId": key}),
            )
            .await;

        if row.usable {
            assert_eq!(
                status, 200,
                "case {case:?}: a symmetric encryption key is associated, got {status} {parsed}"
            );
            assert_eq!(
                reported_key(&emulator, case, &group).await.as_deref(),
                Some(key.as_str()),
                "case {case:?}: the group reports the associated key"
            );
            continue;
        }

        assert_refused(case, status, &parsed);
        assert_eq!(
            reported_key(&emulator, case, &group).await.as_deref(),
            Some(symmetric.as_str()),
            "case {case:?}: a refused association leaves the group on the key it already held"
        );
    }
}

/// The same rule for the account's QUERY RESULTS, the other target `AssociateKmsKey` takes: a
/// key that is not a symmetric encryption key is refused, and the stored results report no
/// encryption key afterwards — while the query itself is unaffected.
#[tokio::test]
async fn associate_kms_key_takes_only_a_symmetric_encryption_key_for_query_results() {
    let emulator = Emulator::new();
    let case = "the account's query results";
    let group = "key-kind/query-results";
    let stream = "stream";

    // A group holding one event, so there is a query with a result to read the key off.
    emulator
        .logs_ok(case, "CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    emulator
        .logs_ok(
            case,
            "CreateLogStream",
            &json!({"logGroupName": group, "logStreamName": stream}),
        )
        .await;
    let timestamp = crate::harness::now_ms() - 60 * 1_000;
    emulator
        .logs_ok(
            case,
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": stream,
                "logEvents": [{"timestamp": timestamp, "message": "an event to query"}],
            }),
        )
        .await;

    for row in rows().into_iter().filter(|row| !row.usable) {
        let case = row.case;
        let key = minted_key(&emulator, case, row.key_spec, row.key_usage).await;
        let (status, parsed) = emulator
            .logs(
                "AssociateKmsKey",
                &json!({"resourceIdentifier": query_results_arn(), "kmsKeyId": key}),
            )
            .await;
        assert_refused(case, status, &parsed);
    }

    // Nothing was recorded for the account's query results: a query still runs, and its
    // results report no encryption key.
    let started = emulator
        .logs_ok(
            case,
            "StartQuery",
            &json!({
                "logGroupName": group,
                "startTime": (timestamp / 1_000) - 300,
                "endTime": (timestamp / 1_000) + 300,
                "queryString": "fields @message",
            }),
        )
        .await;
    let query_id = started["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: StartQuery answers a queryId, got {started}"))
        .to_string();
    let results = completed_query(&emulator, case, &query_id).await;
    assert!(
        results["encryptionKey"].is_null(),
        "case {case:?}: no association was recorded, so the results report no encryption key, \
         got {results}"
    );
    assert!(
        results["results"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "case {case:?}: the refused associations left the account's queries alone, got {results}"
    );

    // The same call with a symmetric encryption key IS recorded, which is what the results
    // then report.
    let symmetric = minted_key(&emulator, case, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await;
    emulator
        .logs_ok(
            case,
            "AssociateKmsKey",
            &json!({"resourceIdentifier": query_results_arn(), "kmsKeyId": symmetric}),
        )
        .await;
    let encrypted = completed_query(&emulator, case, &query_id).await;
    assert_eq!(
        encrypted["encryptionKey"].as_str(),
        Some(symmetric.as_str()),
        "case {case:?}: the results report the key the account's query results are encrypted \
         under, got {encrypted}"
    );
}

/// `GetQueryResults` for `query_id`, read again until the query has finished — the CLOCK owes
/// that transition, so the test waits for the CONDITION rather than for a span, under a
/// deadline generous enough for a loaded host.
async fn completed_query(emulator: &Emulator, case: &str, query_id: &str) -> Value {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
    const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(50);

    let started = std::time::Instant::now();
    loop {
        let answer = emulator
            .logs_ok(case, "GetQueryResults", &json!({"queryId": query_id}))
            .await;
        if answer["status"].as_str() == Some("Complete") {
            return answer;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: the query did not finish within the deadline, last answer {answer}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
