// SPDX-License-Identifier: CC0-1.0

//! What the PIN data operations require of the inputs a PIN block is built from, end to
//! end over the wire.
//!
//! Two rules are under test, each over a table spanning the modelled
//! `PinBlockFormatForPinData` catalog rather than the one format a recording carried:
//!
//! 1. The account number a PIN block binds is the PIN BLOCK FORMAT's requirement, not the
//!    generation or verification attributes': a request naming a format that mixes the
//!    account number into its block without a `PrimaryAccountNumber` is the modelled
//!    `ValidationException` naming that format, the same request WITH one is served, and a
//!    request naming the one format that binds no account number needs none.
//! 2. A PIN block that does not read as a PIN under the key the request named — a block
//!    encrypted under a DIFFERENT PIN encryption key, the only way a well-formed block
//!    fails to decrypt to a PIN field — is refused with one fixed sentence about the
//!    block, naming neither the format the request declared nor the key it named.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::{
    create_key, data, emulator, error_code, error_message, generate_pin_data_body,
    generate_verify, generated_pin_block, ibm3624_attributes, ok_data, pin_block_formats,
    pin_encryption_key, string, translate_pin_data_body, translation_member, visa_pin, Key,
    GENERATE_PIN_DATA_URI, INVALID_PIN_BLOCK, PIN_DATA_PAN, PIN_VERIFICATION_KEY_INDEX,
    TRANSLATE_PIN_DATA_URI, USAGE_IBM3624_PIN_VERIFICATION, USAGE_VISA_PIN_VERIFICATION,
    VERIFY_PIN_DATA_URI,
};

/// Whether a block of `format` mixes the account number into itself, and so requires one
/// of the request.
///
/// Source: the modelled `PinBlockFormatForPinData` documentation — ISO format 0 is
/// "equivalent to the ANSI X9.8, VISA-1, and ECI-1 PIN block formats", format 3 "the same
/// as ISO_Format_0 except that the fill digits are random", and format 4 the AES block,
/// all three of which carry an account-number field; format 1 is the one whose PIN field
/// stands alone, which is why `TranslatePinData`'s own documentation calls it "a format
/// (format 1) that does not require a PAN".
fn binds_account_number(format: &str) -> bool {
    format != "ISO_FORMAT_1"
}

/// The one sentence this service states when a PIN block format requires an account
/// number the request did not carry: the format is the only variable part.
fn pan_required(format: &str) -> String {
    format!(
        "Primary Account Number is required for PIN block format {format}. Please provide a \
         valid PAN value."
    )
}

/// `body` without its `PrimaryAccountNumber`: the modelled member is OPTIONAL, so this is
/// a request the model admits and the format's own requirement is what judges it.
fn without_account_number(mut body: Value) -> Value {
    if let Value::Object(target) = &mut body {
        target.remove("PrimaryAccountNumber");
    }
    body
}

/// The generation attributes for one PIN block format that need no account number of
/// their own, so the only thing that can require one is the format: the IBM 3624 natural
/// PIN, whose value is computed from the cardholder's validation data.
fn natural_pin() -> Value {
    ibm3624_attributes("Ibm3624NaturalPin", &[])
}

#[tokio::test]
async fn the_pin_block_format_is_what_requires_an_account_number() {
    let router = emulator();
    // The table spans the whole modelled `PinBlockFormatForPinData` catalog, so a format
    // the model gains later fails this assertion rather than going untested.
    let covered: BTreeSet<&str> = pin_block_formats()
        .into_iter()
        .map(|(format, _)| format)
        .collect();
    assert_eq!(
        covered,
        BTreeSet::from([
            "ISO_FORMAT_0",
            "ISO_FORMAT_1",
            "ISO_FORMAT_3",
            "ISO_FORMAT_4",
        ]),
        "the table must span every modelled PinBlockFormatForPinData value"
    );

    for (format, key_algorithm) in pin_block_formats() {
        let encryption = pin_encryption_key(&router, key_algorithm).await;
        let generation = create_key(
            &router,
            "TDES_2KEY",
            USAGE_IBM3624_PIN_VERIFICATION,
            generate_verify(),
        )
        .await;
        let body = generate_pin_data_body(
            &generation.arn,
            &encryption.arn,
            natural_pin(),
            format,
            None,
        );
        let case = format!("GeneratePinData {format}");

        // The same request WITH the account number is served whatever the format, so the
        // refusal below is about the account number and nothing else.
        let served = ok_data(&router, GENERATE_PIN_DATA_URI, &body).await;
        let block = string(&served, "EncryptedPinBlock").to_string();
        assert!(
            !block.is_empty(),
            "case {case}: expected an encrypted PIN block, got {served}"
        );

        let (status, parsed) = data(
            &router,
            GENERATE_PIN_DATA_URI,
            &without_account_number(body.clone()),
        )
        .await;
        if !binds_account_number(format) {
            assert_eq!(
                status, 200,
                "case {case}: a format that binds no account number needs none, got \
                 {status} {parsed}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "ValidationException"),
            "case {case}: expected a 400 ValidationException, got {status} {parsed}"
        );
        assert_eq!(
            error_message(&parsed),
            pan_required(format),
            "case {case}: expected the account-number requirement of the format, got {parsed}"
        );

        // The verifying half judges the same requirement the same way: the block it is
        // handed is the one the served request above answered.
        let verify = json!({
            "VerificationKeyIdentifier": generation.arn,
            "EncryptionKeyIdentifier": encryption.arn,
            "VerificationAttributes": ibm3624_attributes(
                "Ibm3624Pin",
                &[("PinOffset", json!("0000"))],
            ),
            "PinBlockFormat": format,
            "PrimaryAccountNumber": PIN_DATA_PAN,
            "EncryptedPinBlock": block,
        });
        let (status, parsed) = data(
            &router,
            VERIFY_PIN_DATA_URI,
            &without_account_number(verify),
        )
        .await;
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "ValidationException"),
            "case VerifyPinData {format}: expected a 400 ValidationException, got \
             {status} {parsed}"
        );
        assert_eq!(
            error_message(&parsed),
            pan_required(format),
            "case VerifyPinData {format}: expected the account-number requirement of the \
             format, got {parsed}"
        );
    }
}

/// The two PIN encryption keys of one algorithm a block can travel under: the one that
/// encrypted it, and another that did not.
async fn two_pin_encryption_keys(
    router: &MultiServiceRouter,
    key_algorithm: &str,
) -> (Key, Key) {
    (
        pin_encryption_key(router, key_algorithm).await,
        pin_encryption_key(router, key_algorithm).await,
    )
}

#[tokio::test]
async fn a_block_the_named_key_cannot_read_is_refused_with_one_fixed_sentence() {
    let router = emulator();
    // Every format a PIN block can be presented in, each with blocks that were encrypted
    // under ANOTHER key of the same algorithm: decrypting one under the key the request
    // names yields bytes that are no PIN field, which is the only reading a caller gets of
    // a mis-paired key. Several blocks per format, because the bytes a wrong key decrypts
    // to can themselves happen to read as a PIN field — that answer is a served
    // translation, not a refusal, and what is asserted here is the sentence every refusal
    // carries.
    const BLOCKS_PER_FORMAT: usize = 4;
    for (format, key_algorithm) in pin_block_formats() {
        let (encrypting, other) = two_pin_encryption_keys(&router, key_algorithm).await;
        let verification = create_key(
            &router,
            "TDES_2KEY",
            USAGE_VISA_PIN_VERIFICATION,
            generate_verify(),
        )
        .await;
        // A format 1 block carries no account number, so it may only be translated into
        // format 1 itself; every other format translates into format 0.
        let member = translation_member(format);
        let outgoing_member = if format == "ISO_FORMAT_1" {
            "IsoFormat1"
        } else {
            "IsoFormat0"
        };
        let outgoing_algorithm = if outgoing_member == "IsoFormat1" {
            key_algorithm
        } else {
            "TDES_2KEY"
        };
        let outgoing = pin_encryption_key(&router, outgoing_algorithm).await;

        let mut refusals = 0;
        for attempt in 0..BLOCKS_PER_FORMAT {
            let block = generated_pin_block(
                &router,
                &verification.arn,
                &encrypting.arn,
                visa_pin(),
                format,
                None,
            )
            .await;
            for (operation, uri, body) in [
                (
                    "TranslatePinData",
                    TRANSLATE_PIN_DATA_URI,
                    translate_pin_data_body(
                        &other.arn,
                        &outgoing.arn,
                        member,
                        outgoing_member,
                        &block,
                    ),
                ),
                (
                    "GeneratePinData",
                    GENERATE_PIN_DATA_URI,
                    generate_pin_data_body(
                        &verification.arn,
                        &other.arn,
                        json!({"VisaPinVerificationValue": {
                            "EncryptedPinBlock": block,
                            "PinVerificationKeyIndex": PIN_VERIFICATION_KEY_INDEX,
                        }}),
                        format,
                        None,
                    ),
                ),
            ] {
                let case = format!("{operation} {format} block {attempt}");
                let (status, parsed) = data(&router, uri, &body).await;
                if status == 200 {
                    // These bytes do read as a PIN field: the operation served the
                    // request, which is an answer and not a refusal to word.
                    continue;
                }
                refusals += 1;
                assert_eq!(
                    (status, error_code(&parsed).as_str()),
                    (400, "ValidationException"),
                    "case {case}: expected a 400 ValidationException, got {status} {parsed}"
                );
                assert_eq!(
                    error_message(&parsed),
                    INVALID_PIN_BLOCK,
                    "case {case}: expected the one sentence about the block, got {parsed}"
                );
            }
        }
        assert!(
            refusals > 0,
            "case {format}: none of the {BLOCKS_PER_FORMAT} blocks under another key was \
             refused, so the rule was never exercised"
        );
    }
}
