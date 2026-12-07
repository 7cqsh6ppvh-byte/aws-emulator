// SPDX-License-Identifier: CC0-1.0

//! How this data plane refuses a key whose `KeyModesOfUse` do not permit the operation,
//! end to end over the wire.
//!
//! The rule: a key that exists, carries the `KeyUsage` the operation accepts, and lacks
//! the mode of use the operation puts it to is the modelled `ValidationException` (HTTP
//! 400) stating ONE sentence — the key the request resolved to, and where the modes each
//! operation accepts are published. The sentence names neither the mode the operation
//! needed nor the operation itself, so what a caller reads does not depend on which
//! operation, which attribute set or which of a call's several keys judged the modes.
//!
//! Each case is one row of a table spanning the class: every place this service judges a
//! key's modes of use — the data, MAC, card data, cryptogram and PIN operations, and both
//! keys of a call that takes two — under both identifier forms the modelled
//! `KeyArnOrKeyAliasType` admits.

use serde_json::{json, Value};

use super::{
    create_alias, create_key, data_json, emulator, hex_chars, hex_data, invalid_key_modes,
    session_key_attributes, CARD, USAGE_CARD_VERIFICATION, USAGE_DATA_ENCRYPTION,
    USAGE_EMV_APP_CRYPTOGRAMS, USAGE_ISO_9797_3_MAC, USAGE_PIN_ENCRYPTION,
    USAGE_VISA_PIN_VERIFICATION,
};

/// A bare alias naming the key under test, in the form the modelled
/// `KeyArnOrKeyAliasType` admits beside a key ARN.
const MODES_ALIAS: &str = "alias/modes-of-use-subject";

/// Every mode of use the control plane's `KeyModesOfUse` carries, less the one the key
/// under test must NOT carry.
///
/// A key created this way meets every other gate of the operation — it exists, it is
/// enabled, and its usage is the one the operation accepts — so the only gate a row below
/// can reach is the modes-of-use one under test.
fn every_mode_but(withheld: &str) -> Value {
    let mut modes = json!({});
    if let Value::Object(target) = &mut modes {
        for mode in ["Encrypt", "Decrypt", "Generate", "Verify", "DeriveKey"] {
            target.insert(mode.to_string(), json!(mode != withheld));
        }
    }
    modes
}

#[tokio::test]
async fn a_key_whose_modes_of_use_do_not_permit_the_operation_names_that_key() {
    let router = emulator();
    let pin_block = hex_chars(16);
    // One row per place this service judges a key's own modes of use: the key the row
    // names carries the usage its member requires and every mode BUT the one that
    // operation needs, and every other key of the same call carries all five modes, so the
    // row reaches the gate it is about.
    //
    // (case, the usage the key under test carries, the mode it is created without, the
    // URI, how the body names the subject and the companion key)
    type Body = fn(&str, &str, &str) -> Value;
    let rows: Vec<(&str, &str, &str, &str, Body)> = vec![
        (
            "EncryptData under a key that cannot encrypt",
            USAGE_DATA_ENCRYPTION,
            "Encrypt",
            "/keys/{subject}/encrypt",
            |_subject, _companion, _block| {
                json!({
                    "PlainText": "0011223344556677",
                    "EncryptionAttributes": {"Symmetric": {"Mode": "ECB"}},
                })
            },
        ),
        (
            "DecryptData under a key that cannot decrypt",
            USAGE_DATA_ENCRYPTION,
            "Decrypt",
            "/keys/{subject}/decrypt",
            |_subject, _companion, _block| {
                json!({
                    "CipherText": "0011223344556677",
                    "DecryptionAttributes": {"Symmetric": {"Mode": "ECB"}},
                })
            },
        ),
        (
            "ReEncryptData whose outgoing key cannot encrypt",
            USAGE_DATA_ENCRYPTION,
            "Encrypt",
            "/keys/{companion}/reencrypt",
            |subject, _companion, _block| {
                json!({
                    "OutgoingKeyIdentifier": subject,
                    "CipherText": "0011223344556677",
                    "IncomingEncryptionAttributes": {"Symmetric": {"Mode": "ECB"}},
                    "OutgoingEncryptionAttributes": {"Symmetric": {"Mode": "ECB"}},
                })
            },
        ),
        (
            "GenerateMac under a key that cannot generate",
            USAGE_ISO_9797_3_MAC,
            "Generate",
            "/mac/generate",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "MessageData": hex_data(8),
                    "GenerationAttributes": {"Algorithm": "ISO9797_ALGORITHM1"},
                })
            },
        ),
        (
            "VerifyMac under a key that cannot verify",
            USAGE_ISO_9797_3_MAC,
            "Verify",
            "/mac/verify",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "MessageData": hex_data(8),
                    "Mac": "00112233",
                    "VerificationAttributes": {"Algorithm": "ISO9797_ALGORITHM1"},
                })
            },
        ),
        (
            "GenerateCardValidationData under a key that cannot generate",
            USAGE_CARD_VERIFICATION,
            "Generate",
            "/cardvalidationdata/generate",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "PrimaryAccountNumber": CARD,
                    "GenerationAttributes": {"CardVerificationValue2": {"CardExpiryDate": "0930"}},
                })
            },
        ),
        (
            "VerifyCardValidationData under a key that cannot verify",
            USAGE_CARD_VERIFICATION,
            "Verify",
            "/cardvalidationdata/verify",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "PrimaryAccountNumber": CARD,
                    "ValidationData": "123",
                    "VerificationAttributes": {"CardVerificationValue2": {"CardExpiryDate": "0930"}},
                })
            },
        ),
        (
            "GenerateAuthRequestCryptogram under a key that cannot derive",
            USAGE_EMV_APP_CRYPTOGRAMS,
            "DeriveKey",
            "/cryptogram/generate",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "MajorKeyDerivationMode": "EMV_OPTION_A",
                    "SessionKeyDerivationAttributes": session_key_attributes(),
                    "TransactionData": hex_chars(16),
                })
            },
        ),
        (
            "VerifyAuthRequestCryptogram under a key that cannot derive",
            USAGE_EMV_APP_CRYPTOGRAMS,
            "DeriveKey",
            "/cryptogram/verify",
            |subject, _companion, _block| {
                json!({
                    "KeyIdentifier": subject,
                    "MajorKeyDerivationMode": "EMV_OPTION_A",
                    "SessionKeyDerivationAttributes": session_key_attributes(),
                    "TransactionData": hex_chars(16),
                    "AuthRequestCryptogram": "00112233445566FF",
                })
            },
        ),
        (
            "GeneratePinData whose encryption key cannot encrypt",
            USAGE_PIN_ENCRYPTION,
            "Encrypt",
            "/pindata/generate",
            |subject, companion, _block| {
                json!({
                    "GenerationKeyIdentifier": companion,
                    "EncryptionKeyIdentifier": subject,
                    "GenerationAttributes": {"VisaPin": {"PinVerificationKeyIndex": 1}},
                    "PinBlockFormat": "ISO_FORMAT_0",
                    "PrimaryAccountNumber": CARD,
                })
            },
        ),
        (
            "GeneratePinData whose generation key cannot generate",
            USAGE_VISA_PIN_VERIFICATION,
            "Generate",
            "/pindata/generate",
            |subject, companion, _block| {
                json!({
                    "GenerationKeyIdentifier": subject,
                    "EncryptionKeyIdentifier": companion,
                    "GenerationAttributes": {"VisaPin": {"PinVerificationKeyIndex": 1}},
                    "PinBlockFormat": "ISO_FORMAT_0",
                    "PrimaryAccountNumber": CARD,
                })
            },
        ),
        (
            "VerifyPinData whose encryption key cannot decrypt",
            USAGE_PIN_ENCRYPTION,
            "Decrypt",
            "/pindata/verify",
            |subject, companion, block| {
                json!({
                    "VerificationKeyIdentifier": companion,
                    "EncryptionKeyIdentifier": subject,
                    "VerificationAttributes": {
                        "VisaPin": {"PinVerificationKeyIndex": 1, "VerificationValue": "1234"},
                    },
                    "PinBlockFormat": "ISO_FORMAT_0",
                    "PrimaryAccountNumber": CARD,
                    "EncryptedPinBlock": block,
                })
            },
        ),
        (
            "VerifyPinData whose verification key cannot verify",
            USAGE_VISA_PIN_VERIFICATION,
            "Verify",
            "/pindata/verify",
            |subject, companion, block| {
                json!({
                    "VerificationKeyIdentifier": subject,
                    "EncryptionKeyIdentifier": companion,
                    "VerificationAttributes": {
                        "VisaPin": {"PinVerificationKeyIndex": 1, "VerificationValue": "1234"},
                    },
                    "PinBlockFormat": "ISO_FORMAT_0",
                    "PrimaryAccountNumber": CARD,
                    "EncryptedPinBlock": block,
                })
            },
        ),
        (
            "TranslatePinData whose incoming key cannot decrypt",
            USAGE_PIN_ENCRYPTION,
            "Decrypt",
            "/pindata/translate",
            |subject, companion, block| {
                json!({
                    "IncomingKeyIdentifier": subject,
                    "OutgoingKeyIdentifier": companion,
                    "IncomingTranslationAttributes": {"IsoFormat0": {"PrimaryAccountNumber": CARD}},
                    "OutgoingTranslationAttributes": {"IsoFormat0": {"PrimaryAccountNumber": CARD}},
                    "EncryptedPinBlock": block,
                })
            },
        ),
        (
            "TranslatePinData whose outgoing key cannot encrypt",
            USAGE_PIN_ENCRYPTION,
            "Encrypt",
            "/pindata/translate",
            |subject, companion, block| {
                json!({
                    "IncomingKeyIdentifier": companion,
                    "OutgoingKeyIdentifier": subject,
                    "IncomingTranslationAttributes": {"IsoFormat0": {"PrimaryAccountNumber": CARD}},
                    "OutgoingTranslationAttributes": {"IsoFormat0": {"PrimaryAccountNumber": CARD}},
                    "EncryptedPinBlock": block,
                })
            },
        ),
    ];

    for (index, (case, usage, withheld, uri, body)) in rows.into_iter().enumerate() {
        let subject = create_key(&router, "TDES_2KEY", usage, every_mode_but(withheld)).await;
        // The companion key of a call that takes two: the usage that call's other member
        // requires, with every mode, so it meets every gate of its own. Both keys of a
        // TRANSLATION are PIN encryption keys; the PIN data pair is one PIN encryption key
        // and one PIN verification key; every other call's two keys share a usage.
        let companion_usage = match (uri, usage) {
            ("/pindata/translate", _) => USAGE_PIN_ENCRYPTION,
            (_, USAGE_PIN_ENCRYPTION) => USAGE_VISA_PIN_VERIFICATION,
            (_, USAGE_VISA_PIN_VERIFICATION) => USAGE_PIN_ENCRYPTION,
            (_, other) => other,
        };
        let companion = create_key(
            &router,
            "TDES_2KEY",
            companion_usage,
            json!({"NoRestrictions": true}),
        )
        .await;
        // One alias per row, bound to that row's own key: the refusal states the
        // CANONICAL key ARN whichever form named the key.
        let alias = format!("{MODES_ALIAS}-{index}");
        create_alias(&router, &alias, &subject.arn).await;

        for (form, named) in [
            ("its key ARN", subject.arn.clone()),
            ("an alias bound to it", alias.clone()),
        ] {
            let case = format!("{case} by {form}");
            let request = body(&named, &companion.arn, &pin_block);
            let uri = uri
                .replace("{subject}", &super::encoded(&named))
                .replace("{companion}", &super::encoded(&companion.arn));
            let answer = data_json(&router, &uri, &request).await;
            assert_eq!(
                (answer.status, answer.code()),
                (400, "ValidationException"),
                "case {case}: expected a 400 ValidationException, got {answer:?}"
            );
            assert_eq!(
                answer.message(),
                invalid_key_modes(&subject.arn),
                "case {case}: expected the one modes-of-use sentence over the canonical \
                 key ARN, got {answer:?}"
            );
            for mode in ["Encrypt", "Decrypt", "Generate", "Verify", "DeriveKey"] {
                assert!(
                    !answer.message().contains(mode),
                    "case {case}: the sentence must not name a mode of use, got {answer:?}"
                );
            }
        }
    }
}
