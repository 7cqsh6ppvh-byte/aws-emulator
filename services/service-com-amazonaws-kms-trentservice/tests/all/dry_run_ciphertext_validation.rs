// SPDX-License-Identifier: CC0-1.0

//! Which checks a `DryRun` request runs before it is refused, and the one modifier that
//! takes the ciphertext out of them.
//!
//! The rule under test: an operation that takes `DryRun` runs exactly the checks the call it
//! stands in for runs — the ciphertext it carries included — and is then refused
//! `DryRunOperationException`, producing and consuming nothing. `DryRunModifiers` is the one
//! waiver: "when set to `IGNORE_CIPHERTEXT`, KMS performs only authorization validation
//! without ciphertext validation. This allows you to test permissions without requiring a
//! valid ciphertext blob"
//! (`smithy_query(query="doc",shape="DecryptRequest",member="DryRunModifiers")`, whose
//! wording `ReEncryptRequest` repeats), so such a request's ciphertext is never parsed,
//! resolved or opened and the key it is judged on is the one the REQUEST names — "this
//! parameter is required … when `DryRun` is `true` and `DryRunModifiers` is set to
//! `IGNORE_CIPHERTEXT`"
//! (`smithy_query(query="doc",shape="DecryptRequest",member="KeyId")`).
//!
//! The tables differ along what the rule generalises over: whether the waiver is asked for,
//! the FORM of the ciphertext the request carries (none at all, bytes that are no ciphertext
//! of this endpoint, a ciphertext of another key, a ciphertext the named key did seal), the
//! operation that takes the switch, and — for the checks the waiver does NOT drop — what is
//! wrong with the key the request named.

use serde_json::{json, Value};

use super::harness::{
    b64, call, create_key, error_code, error_message, ok, router, text, unb64, REGION,
};

/// The whole of the message KMS words a dry-run refusal with: fixed text, no variable parts.
const DRY_RUN_MESSAGE: &str = "The request would have succeeded, but the DryRun option is set.";

/// The one `DryRunModifierType` the model declares
/// (`smithy_query(query="shape",shape="DryRunModifierType")` reports the single value
/// `IGNORE_CIPHERTEXT`).
const IGNORE_CIPHERTEXT: &str = "IGNORE_CIPHERTEXT";

/// Bytes no key of this endpoint ever sealed: a placeholder of the kind a permission probe
/// sends when it has no ciphertext to hand.
fn opaque(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 256) as u8).collect()
}

/// A dry run that waives ciphertext validation is refused with the dry-run sentence whatever
/// ciphertext it carries — none at all included — and the one that does NOT waive it answers
/// for the ciphertext first.
#[tokio::test]
async fn the_waiver_decides_whether_a_dry_run_examines_the_ciphertext() {
    let router = router();
    let payload = b"a plaintext a probe never sends".to_vec();

    let key = create_key(&router, &json!({"Description": "dry run waiver"})).await;
    let key_id = text("setup", &key, "KeyId");
    let other = create_key(&router, &json!({"Description": "another key"})).await;
    let other_id = text("setup", &other, "KeyId");

    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": key_id, "Plaintext": b64(&payload)}),
    )
    .await;
    let blob = text("setup", &sealed, "CiphertextBlob");
    let elsewhere = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": other_id, "Plaintext": b64(&payload)}),
    )
    .await;
    let other_blob = text("setup", &elsewhere, "CiphertextBlob");

    // (the case, the `Decrypt` request, the error class it is refused with)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the waiver, with no ciphertext at all",
            json!({"KeyId": key_id, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "the waiver, with bytes that are no ciphertext of this endpoint",
            json!({"KeyId": key_id, "CiphertextBlob": b64(&opaque(96)), "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "the waiver, with a ciphertext another key sealed",
            json!({"KeyId": key_id, "CiphertextBlob": other_blob, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "the waiver, with the ciphertext this key did seal",
            json!({"KeyId": key_id, "CiphertextBlob": blob, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "no waiver, with the ciphertext this key did seal",
            json!({"KeyId": key_id, "CiphertextBlob": blob, "DryRun": true}),
            "DryRunOperationException",
        ),
        (
            // The ciphertext IS validated without the waiver, so the request is answered
            // for the ciphertext rather than for the switch.
            "no waiver, with bytes that are no ciphertext of this endpoint",
            json!({"KeyId": key_id, "CiphertextBlob": b64(&opaque(96)), "DryRun": true}),
            "InvalidCiphertextException",
        ),
        (
            "no waiver, with a ciphertext another key sealed",
            json!({"KeyId": key_id, "CiphertextBlob": other_blob, "DryRun": true}),
            "IncorrectKeyException",
        ),
        (
            // The modifier "only applies when DryRun is set to true", so it waives nothing
            // for a real call.
            "the modifier without the switch",
            json!({"KeyId": key_id, "CiphertextBlob": b64(&opaque(96)),
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "InvalidCiphertextException",
        ),
    ];

    for (case, request, expected) in rows {
        let (status, body) = call(&router, REGION, "Decrypt", &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, expected),
            "case {case}: expected HTTP 400 {expected}, got {status} with {body}"
        );
        if expected == "DryRunOperationException" {
            let answered = error_message(&body);
            assert_eq!(
                answered, DRY_RUN_MESSAGE,
                "case {case}: expected {DRY_RUN_MESSAGE:?}, got {answered:?}"
            );
        }
    }

    // Nothing any of those requests touched was produced or consumed: the ciphertext still
    // opens, under the key that sealed it.
    let opened = ok(
        &router,
        "Decrypt",
        &json!({"CiphertextBlob": blob, "KeyId": key_id}),
    )
    .await;
    assert_eq!(
        unb64("after the dry runs", &opened, "Plaintext"),
        payload,
        "a dry run consumes nothing: the ciphertext still opens"
    );
}

/// `ReEncrypt` reads the same modifier the same way: the source ciphertext is examined
/// unless the waiver is asked for, and the refusal is the one sentence either way.
#[tokio::test]
async fn the_waiver_reads_the_same_on_every_operation_that_takes_a_ciphertext() {
    let router = router();
    let source = create_key(&router, &json!({"Description": "source"})).await;
    let source_id = text("setup", &source, "KeyId");
    let destination = create_key(&router, &json!({"Description": "destination"})).await;
    let destination_id = text("setup", &destination, "KeyId");
    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": source_id, "Plaintext": b64(b"re-encrypted later")}),
    )
    .await;
    let blob = text("setup", &sealed, "CiphertextBlob");

    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the waiver, with no ciphertext at all",
            json!({"SourceKeyId": source_id, "DestinationKeyId": destination_id,
                   "DryRun": true, "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "the waiver, with bytes that are no ciphertext of this endpoint",
            json!({"SourceKeyId": source_id, "DestinationKeyId": destination_id,
                   "CiphertextBlob": b64(&opaque(96)), "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
        ),
        (
            "no waiver, with the ciphertext the source key sealed",
            json!({"DestinationKeyId": destination_id, "CiphertextBlob": blob,
                   "DryRun": true}),
            "DryRunOperationException",
        ),
        (
            "no waiver, with bytes that are no ciphertext of this endpoint",
            json!({"DestinationKeyId": destination_id, "CiphertextBlob": b64(&opaque(96)),
                   "DryRun": true}),
            "InvalidCiphertextException",
        ),
    ];

    for (case, request, expected) in rows {
        let (status, body) = call(&router, REGION, "ReEncrypt", &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, expected),
            "case {case}: expected HTTP 400 {expected}, got {status} with {body}"
        );
        if expected == "DryRunOperationException" {
            let answered = error_message(&body);
            assert_eq!(
                answered, DRY_RUN_MESSAGE,
                "case {case}: expected {DRY_RUN_MESSAGE:?}, got {answered:?}"
            );
        }
    }
}

/// The waiver drops the CIPHERTEXT from the checks and nothing else: the request, the key it
/// names and that key's state are judged exactly as they are for a real call, so a dry run
/// reports the refusal the call it stands in for would have earned.
#[tokio::test]
async fn the_waiver_drops_the_ciphertext_and_no_other_check() {
    let router = router();
    let key = create_key(&router, &json!({"Description": "checked anyway"})).await;
    let key_id = text("setup", &key, "KeyId");
    let signing = create_key(
        &router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_id = text("setup", &signing, "KeyId");
    let disabled = create_key(&router, &json!({"Description": "disabled"})).await;
    let disabled_id = text("setup", &disabled, "KeyId");
    ok(&router, "DisableKey", &json!({"KeyId": disabled_id})).await;

    // A key id of the form KMS issues that names no key of this account.
    let absent = "00000000-0000-4000-8000-000000000000";
    let account = engine::emulator_account_id();

    // (the case, the `Decrypt` request, the error class, the message it carries)
    let rows: Vec<(&str, Value, &str, Option<String>)> = vec![
        (
            // With no ciphertext to read a key out of, the member the model makes
            // required for this case is what names one.
            "no KeyId at all",
            json!({"DryRun": true, "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "ValidationException",
            None,
        ),
        (
            "a KeyId that names no key of this account",
            json!({"KeyId": absent, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "NotFoundException",
            Some(format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/{absent}' does not exist"
            )),
        ),
        (
            "a KeyId that names a key whose usage is not encryption",
            json!({"KeyId": signing_id, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "InvalidKeyUsageException",
            None,
        ),
        (
            "a KeyId that names a key the account disabled",
            json!({"KeyId": disabled_id, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DisabledException",
            None,
        ),
        (
            "a KeyId that names a usable encryption key",
            json!({"KeyId": key_id, "DryRun": true,
                   "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
            "DryRunOperationException",
            Some(DRY_RUN_MESSAGE.to_string()),
        ),
    ];

    for (case, request, expected, message) in rows {
        let (status, body) = call(&router, REGION, "Decrypt", &request).await;
        assert_eq!(
            error_code(&body).as_str(),
            expected,
            "case {case}: expected {expected}, got {status} with {body}"
        );
        if let Some(message) = message {
            let answered = error_message(&body);
            assert_eq!(
                answered, message,
                "case {case}: expected {message:?}, got {answered:?}"
            );
        }
    }

    // The absent `KeyId` is reported as the malformed request it is: the refusal says
    // which member such a request has to carry.
    let (_, body) = call(
        &router,
        REGION,
        "Decrypt",
        &json!({"DryRun": true, "DryRunModifiers": [IGNORE_CIPHERTEXT]}),
    )
    .await;
    assert_eq!(
        error_message(&body),
        "KeyId is required when DryRunModifiers is IGNORE_CIPHERTEXT",
        "case no KeyId at all: the refusal says which member the request has to carry, got \
         {body}"
    );
}
