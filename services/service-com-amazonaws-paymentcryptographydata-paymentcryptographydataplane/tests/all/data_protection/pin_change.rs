// SPDX-License-Identifier: CC0-1.0

//! The EMV offline PIN change script, end to end over the wire:
//! `GenerateMacEmvPinChange`.
//!
//! Every call goes through the real `MultiServiceRouter` of the parent suite, and the
//! keys these cases use are minted by the CONTROL plane's own `CreateKey` / `CreateAlias`
//! on the SAME engine — so what is asserted here is what a signed SDK request observes
//! against a running emulator, over the key material that service stored.
//!
//! The rule under test: the script this operation answers is the published EMV secure
//! messaging computation over the PERSISTED keys the request names and nothing else —
//! the new PIN is read out of the block it arrived in under the PEK, written into an ISO
//! format 2 block, enciphered under the session key the issuer master key for
//! confidentiality (IMK-SMC) derives for that card and session, and the APDU command with
//! that block appended is MAC'd under the session key the one for integrity (IMK-SMI)
//! derives for the same card and session. So the same request answers the same script
//! twice, every input the derivation reads changes it, the PIN rather than the block it
//! arrived in is what the script carries, and each key reports the canonical ARN and the
//! check value the control plane holds for it.
//!
//! Each case is one row of a table spanning the class the rule generalises over — every
//! member of the modelled `DerivationMethodAttributes` union, both
//! `MajorKeyDerivationMode` options, both issuer master key algorithms, both modelled
//! `EmvEncryptionMode` values and every pairing of the modelled `PinBlockPaddingType` and
//! `PinBlockLengthPosition` catalogs — rather than the single row the issue named.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::{
    control, create_key, data, derive_key, emulator, encrypt_decrypt, error_code, error_message,
    generate_verify, generated_pin_block, ok_data, pin_encryption_key, string,
    translate_pin_data_body, visa_pin, Key, EMV_ENCRYPTION_MODE_VALUES, ISSUER_MASTER_KEY_ALGORITHMS,
    MAJOR_KEY_DERIVATION_MODE_VALUES, PIN_DATA_PAN, TRANSLATE_PIN_DATA_URI,
    USAGE_DATA_ENCRYPTION, USAGE_EMV_APP_CRYPTOGRAMS, USAGE_EMV_CONFIDENTIALITY,
    USAGE_PIN_ENCRYPTION, USAGE_VISA_PIN_VERIFICATION,
};

/// `POST /macemvpinchange/generate`, the URI the model binds `GenerateMacEmvPinChange`
/// to.
const MAC_EMV_PIN_CHANGE_URI: &str = "/macemvpinchange/generate";

/// The `KeyUsage` an EMV issuer master key for secure messaging integrity carries, from
/// the control plane's modelled `KeyUsage`: the IMK-SMI "used to authenticate the issuer
/// script response" (`GenerateMacEmvPinChange$SecureMessagingIntegrityKeyIdentifier`).
/// Its confidentiality counterpart is the parent suite's `USAGE_EMV_CONFIDENTIALITY`.
const USAGE_EMV_INTEGRITY: &str = "TR31_E2_EMV_MKEY_INTEGRITY";

/// The card these cases work with, beside the parent suite's `PIN_DATA_PAN`: its sequence
/// number (`NumberLengthEquals2`), the transaction counter the counter-diversified methods
/// carry (`HexLengthEquals4`) and the application cryptogram the others carry
/// (`ApplicationCryptogramType`).
const PAN_SEQUENCE_NUMBER: &str = "01";
const TRANSACTION_COUNTER: &str = "0005";
const APPLICATION_CRYPTOGRAM: &str = "4F0AB5C1D2E3F405";

/// The APDU command the issuer script carries, within `CommandMessageDataType` (16..1024
/// hexadecimal characters).
const MESSAGE_DATA: &str = "8424000210A5C7D9E1";

/// How many hexadecimal characters one enciphered Triple DES block carries.
const ONE_CIPHER_BLOCK: usize = 16;

/// How many an ISO/IEC 7816-4 padded PIN block carries: the PIN field, a pad byte and
/// zeros to the next whole Triple DES block.
const TWO_CIPHER_BLOCKS: usize = 32;

/// The keys one `GenerateMacEmvPinChange` call runs under: the PEK the new PIN arrives
/// under, the two secure messaging issuer master keys, and the issuer master key for
/// cryptograms the Amex and Visa methods name.
struct PinChangeKeys {
    pek: Key,
    integrity: Key,
    confidentiality: Key,
    authorization_request: Key,
}

/// Mint that set through the control plane's own `CreateKey`, with the modes of use each
/// key is put to: the PEK's block is READ, so it carries Decrypt, and every issuer master
/// key is DERIVED from, so each carries DeriveKey.
async fn pin_change_keys(router: &MultiServiceRouter, key_algorithm: &str) -> PinChangeKeys {
    PinChangeKeys {
        pek: pin_encryption_key(router, "TDES_2KEY").await,
        integrity: create_key(router, key_algorithm, USAGE_EMV_INTEGRITY, derive_key()).await,
        confidentiality: create_key(
            router,
            key_algorithm,
            USAGE_EMV_CONFIDENTIALITY,
            derive_key(),
        )
        .await,
        authorization_request: create_key(
            router,
            key_algorithm,
            USAGE_EMV_APP_CRYPTOGRAMS,
            derive_key(),
        )
        .await,
    }
}

/// The `GenerateMacEmvPinChange` request body.
fn pin_change_body(
    keys: &PinChangeKeys,
    attributes: &Value,
    format: &str,
    encrypted_pin_block: &str,
    message_data: &str,
) -> Value {
    json!({
        "NewPinPekIdentifier": keys.pek.arn,
        "NewEncryptedPinBlock": encrypted_pin_block,
        "PinBlockFormat": format,
        "SecureMessagingIntegrityKeyIdentifier": keys.integrity.arn,
        "SecureMessagingConfidentialityKeyIdentifier": keys.confidentiality.arn,
        "MessageData": message_data,
        "DerivationMethodAttributes": attributes,
    })
}

/// One EMV common attribute set, with the card it names and the layout members a case
/// names.
fn emv_common_attributes(
    major_key_derivation_mode: &str,
    pan: &str,
    pan_sequence_number: &str,
    application_cryptogram: &str,
    layout: (&str, &str, &str),
) -> Value {
    let (mode, padding, length_position) = layout;
    json!({"EmvCommon": {
        "MajorKeyDerivationMode": major_key_derivation_mode,
        "PrimaryAccountNumber": pan,
        "PanSequenceNumber": pan_sequence_number,
        "ApplicationCryptogram": application_cryptogram,
        "Mode": mode,
        "PinBlockPaddingType": padding,
        "PinBlockLengthPosition": length_position,
    }})
}

/// The layout the cases that are not about the layout name: one unpadded block,
/// enciphered in the first of the modelled modes.
const PLAIN_LAYOUT: (&str, &str, &str) = ("ECB", "NO_PADDING", "NONE");

/// The EMV common attribute set for this suite's own card, with `PLAIN_LAYOUT`.
fn emv_common(major_key_derivation_mode: &str) -> Value {
    emv_common_attributes(
        major_key_derivation_mode,
        PIN_DATA_PAN,
        PAN_SEQUENCE_NUMBER,
        APPLICATION_CRYPTOGRAM,
        PLAIN_LAYOUT,
    )
}

/// Every member of the modelled `DerivationMethodAttributes` union, with the attributes it
/// carries for one card, whether the method reports `VisaAmexDerivationOutputs`, and
/// WHICH value its session keys are diversified by.
///
/// Source: that union's own members
/// (`smithy_query(query="shape",shape="DerivationMethodAttributes")`: EmvCommon, Amex,
/// Visa, Emv2000, Mastercard) and each member's required shape — the EMV common and
/// Mastercard methods carry the transaction's application cryptogram, the Amex, Visa and
/// EMV2000 methods its transaction counter, and the Amex and Visa methods alone name the
/// issuer master key for cryptograms.
fn derivation_methods(
    major_key_derivation_mode: &str,
    authorization_request_key: &str,
) -> Vec<(&'static str, Value, bool, &'static str)> {
    let counter_method = |member: &str| {
        json!({member: {
            "MajorKeyDerivationMode": major_key_derivation_mode,
            "PrimaryAccountNumber": PIN_DATA_PAN,
            "PanSequenceNumber": PAN_SEQUENCE_NUMBER,
            "ApplicationTransactionCounter": TRANSACTION_COUNTER,
            "AuthorizationRequestKeyIdentifier": authorization_request_key,
        }})
    };
    vec![
        (
            "EmvCommon",
            emv_common(major_key_derivation_mode),
            false,
            "ApplicationCryptogram",
        ),
        (
            "Mastercard",
            json!({"Mastercard": {
                "MajorKeyDerivationMode": major_key_derivation_mode,
                "PrimaryAccountNumber": PIN_DATA_PAN,
                "PanSequenceNumber": PAN_SEQUENCE_NUMBER,
                "ApplicationCryptogram": APPLICATION_CRYPTOGRAM,
            }}),
            false,
            "ApplicationCryptogram",
        ),
        (
            "Emv2000",
            json!({"Emv2000": {
                "MajorKeyDerivationMode": major_key_derivation_mode,
                "PrimaryAccountNumber": PIN_DATA_PAN,
                "PanSequenceNumber": PAN_SEQUENCE_NUMBER,
                "ApplicationTransactionCounter": TRANSACTION_COUNTER,
            }}),
            false,
            "ApplicationTransactionCounter",
        ),
        (
            "Amex",
            counter_method("Amex"),
            true,
            "ApplicationTransactionCounter",
        ),
        (
            "Visa",
            counter_method("Visa"),
            true,
            "ApplicationTransactionCounter",
        ),
    ]
}

/// An encrypted PIN block of a drawn PIN under `pek`, in `format`: `GeneratePinData`'s own
/// answer, so the block this suite presents to the PIN change operation is one this
/// emulator really produced under that key.
async fn new_pin_block(router: &MultiServiceRouter, pek: &str, format: &str) -> String {
    let verification = create_key(
        router,
        "TDES_2KEY",
        USAGE_VISA_PIN_VERIFICATION,
        generate_verify(),
    )
    .await;
    generated_pin_block(router, &verification.arn, pek, visa_pin(), format, None).await
}

/// The script one answer carries: the enciphered PIN block and its MAC.
fn script(parsed: &Value) -> (String, String) {
    (
        string(parsed, "EncryptedPinBlock").to_string(),
        string(parsed, "Mac").to_string(),
    )
}

/// The script one call answers for one request.
async fn answered_script(
    router: &MultiServiceRouter,
    keys: &PinChangeKeys,
    attributes: &Value,
    format: &str,
    encrypted_pin_block: &str,
    message_data: &str,
) -> (String, String) {
    let body = pin_change_body(keys, attributes, format, encrypted_pin_block, message_data);
    script(&ok_data(router, MAC_EMV_PIN_CHANGE_URI, &body).await)
}

/// `body` with one member replaced, so a case varies exactly one thing.
fn with_member(body: &Value, member: &str, value: Value) -> Value {
    let mut body = body.clone();
    if let Value::Object(target) = &mut body {
        target.insert(member.to_string(), value);
    }
    body
}

/// Assert `value` is uppercase hexadecimal of `characters` characters, which is what every
/// data member of this model admits (`@pattern ^[0-9a-fA-F]+$`) within the output member's
/// own length bounds.
fn hex_of_length(case: &str, member: &str, value: &str, characters: usize) {
    assert_eq!(
        value.len(),
        characters,
        "case {case:?}: expected {member} of {characters} hexadecimal characters, got {value:?}"
    );
    assert!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte)),
        "case {case:?}: expected {member} in uppercase hexadecimal, got {value:?}"
    );
}

#[tokio::test]
async fn every_derivation_method_answers_a_script_its_own_keys_computed() {
    let router = emulator();
    // The table spans the whole modelled `DerivationMethodAttributes` union and both
    // `MajorKeyDerivationMode` options: a member or an option the model gains later fails
    // this assertion rather than going untested.
    let covered: BTreeSet<&str> = derivation_methods("EMV_OPTION_A", "alias/unused")
        .iter()
        .map(|(member, _, _, _)| *member)
        .collect();
    assert_eq!(
        covered,
        ["Amex", "Emv2000", "EmvCommon", "Mastercard", "Visa"]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "the derivation table must span the modelled DerivationMethodAttributes members"
    );
    assert_eq!(
        MAJOR_KEY_DERIVATION_MODE_VALUES
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        ["EMV_OPTION_A", "EMV_OPTION_B"]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "the option table must span the modelled MajorKeyDerivationMode catalog, which is \
         {MAJOR_KEY_DERIVATION_MODE_VALUES:?}"
    );

    for key_algorithm in ISSUER_MASTER_KEY_ALGORITHMS {
        let keys = pin_change_keys(&router, key_algorithm).await;
        let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_0").await;
        for mode in MAJOR_KEY_DERIVATION_MODE_VALUES {
            // (what the method's session keys are diversified by, the script it answered)
            let mut answers: Vec<(&str, (String, String))> = Vec::new();
            for (member, attributes, reports_visa_amex, diversified_by) in
                derivation_methods(mode, &keys.authorization_request.arn)
            {
                let case = format!("{key_algorithm}/{mode}/{member}");
                let body = pin_change_body(&keys, &attributes, "ISO_FORMAT_0", &block, MESSAGE_DATA);
                let parsed = ok_data(&router, MAC_EMV_PIN_CHANGE_URI, &body).await;
                // Each key reports the canonical ARN and the check value the control plane
                // computed for it, in that key's own pair of output members.
                for (arn_member, check_value_member, key) in [
                    ("NewPinPekArn", "NewPinPekKeyCheckValue", &keys.pek),
                    (
                        "SecureMessagingIntegrityKeyArn",
                        "SecureMessagingIntegrityKeyCheckValue",
                        &keys.integrity,
                    ),
                    (
                        "SecureMessagingConfidentialityKeyArn",
                        "SecureMessagingConfidentialityKeyCheckValue",
                        &keys.confidentiality,
                    ),
                ] {
                    assert_eq!(
                        (
                            string(&parsed, arn_member),
                            string(&parsed, check_value_member)
                        ),
                        (key.arn.as_str(), key.key_check_value.as_str()),
                        "case {case:?}: expected {arn_member} to be the key it named, got {parsed}"
                    );
                }
                let (encrypted, mac) = script(&parsed);
                // One ISO format 2 PIN block enciphered under the derived double-length
                // Triple DES session key is one cipher block, and the EMV MAC is one too —
                // each inside its output member's own modelled bounds.
                hex_of_length(&case, "EncryptedPinBlock", &encrypted, ONE_CIPHER_BLOCK);
                hex_of_length(&case, "Mac", &mac, ONE_CIPHER_BLOCK);
                let visa_amex = parsed.get("VisaAmexDerivationOutputs");
                assert_eq!(
                    visa_amex.is_some(),
                    reports_visa_amex,
                    "case {case:?}: VisaAmexDerivationOutputs is reported by the Amex and Visa \
                     methods alone, got {parsed}"
                );
                if let Some(outputs) = visa_amex {
                    assert_eq!(
                        (
                            string(outputs, "AuthorizationRequestKeyArn"),
                            string(outputs, "AuthorizationRequestKeyCheckValue")
                        ),
                        (
                            keys.authorization_request.arn.as_str(),
                            keys.authorization_request.key_check_value.as_str()
                        ),
                        "case {case:?}: expected the IMK-AC the method named, got {parsed}"
                    );
                    assert!(
                        outputs.get("CurrentPinPekArn").is_none(),
                        "case {case:?}: no current PIN was named, got {parsed}"
                    );
                }
                // The answer is computed from the stored key material and the request
                // alone, so asking again answers the same script.
                let again = ok_data(&router, MAC_EMV_PIN_CHANGE_URI, &body).await;
                assert_eq!(
                    script(&again),
                    (encrypted.clone(), mac.clone()),
                    "case {case:?}: expected the same script on a second call, got {again}"
                );
                answers.push((diversified_by, (encrypted, mac)));
            }
            // The session step is diversified by the one value the method's own attributes
            // carry, so two methods that carry the same value for the same card derive the
            // same keys and answer the same script, and methods diversified by different
            // values do not.
            for (left, left_script) in &answers {
                for (right, right_script) in &answers {
                    assert_eq!(
                        left_script == right_script,
                        left == right,
                        "case {key_algorithm}/{mode}: a script is diversified by the method's \
                         own value, so {left} and {right} must {}agree, got {left_script:?} and \
                         {right_script:?}",
                        if left == right { "" } else { "dis" }
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn the_script_is_bound_to_every_input_it_is_computed_from() {
    let router = emulator();
    let keys = pin_change_keys(&router, "TDES_2KEY").await;
    // A format 1 block binds no account number, so the rows below may vary the card the
    // keys are derived for while the PIN the block carries stays the same one.
    let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_1").await;
    let base = emv_common("EMV_OPTION_A");
    let (encrypted, mac) =
        answered_script(&router, &keys, &base, "ISO_FORMAT_1", &block, MESSAGE_DATA).await;

    // Another key of each secure messaging usage, to swap one at a time.
    let other_integrity = create_key(&router, "TDES_2KEY", USAGE_EMV_INTEGRITY, derive_key()).await;
    let other_confidentiality =
        create_key(&router, "TDES_2KEY", USAGE_EMV_CONFIDENTIALITY, derive_key()).await;
    let with_keys = |integrity: &Key, confidentiality: &Key| PinChangeKeys {
        pek: keys.pek.clone(),
        integrity: integrity.clone(),
        confidentiality: confidentiality.clone(),
        authorization_request: keys.authorization_request.clone(),
    };
    // One row per input the script is computed from: the attributes, the APDU command, the
    // keys, and whether the ENCIPHERED BLOCK changes — the MAC covers everything, so it
    // changes in every row.
    let rows: Vec<(&str, Value, &str, PinChangeKeys, bool)> = vec![
        (
            // "the mac of the issuer script containing message data and appended target
            // encrypted pin block" (`Mac`): the APDU command is MAC'd, not enciphered.
            "another APDU command",
            base.clone(),
            "8424000208B1C2D3E4F5061728",
            with_keys(&keys.integrity, &keys.confidentiality),
            false,
        ),
        (
            "another integrity master key",
            base.clone(),
            MESSAGE_DATA,
            with_keys(&other_integrity, &keys.confidentiality),
            false,
        ),
        (
            "another confidentiality master key",
            base.clone(),
            MESSAGE_DATA,
            with_keys(&keys.integrity, &other_confidentiality),
            true,
        ),
        (
            "another major key derivation option",
            emv_common("EMV_OPTION_B"),
            MESSAGE_DATA,
            with_keys(&keys.integrity, &keys.confidentiality),
            true,
        ),
        (
            "another card",
            emv_common_attributes(
                "EMV_OPTION_A",
                "5500005555555559",
                PAN_SEQUENCE_NUMBER,
                APPLICATION_CRYPTOGRAM,
                PLAIN_LAYOUT,
            ),
            MESSAGE_DATA,
            with_keys(&keys.integrity, &keys.confidentiality),
            true,
        ),
        (
            "another PAN sequence number",
            emv_common_attributes(
                "EMV_OPTION_A",
                PIN_DATA_PAN,
                "02",
                APPLICATION_CRYPTOGRAM,
                PLAIN_LAYOUT,
            ),
            MESSAGE_DATA,
            with_keys(&keys.integrity, &keys.confidentiality),
            true,
        ),
        (
            "another application cryptogram",
            emv_common_attributes(
                "EMV_OPTION_A",
                PIN_DATA_PAN,
                PAN_SEQUENCE_NUMBER,
                "A1B2C3D4E5F60718",
                PLAIN_LAYOUT,
            ),
            MESSAGE_DATA,
            with_keys(&keys.integrity, &keys.confidentiality),
            true,
        ),
    ];
    for (case, attributes, message_data, row_keys, block_changes) in rows {
        let (other_encrypted, other_mac) = answered_script(
            &router,
            &row_keys,
            &attributes,
            "ISO_FORMAT_1",
            &block,
            message_data,
        )
        .await;
        assert_ne!(
            other_mac, mac,
            "case {case:?}: expected another MAC, got {other_mac}"
        );
        assert_eq!(
            other_encrypted != encrypted,
            block_changes,
            "case {case:?}: expected the enciphered PIN block to {}change, got \
             {other_encrypted} against {encrypted}",
            if block_changes { "" } else { "not " }
        );
    }
}

#[tokio::test]
async fn the_pin_is_what_the_script_carries_whatever_block_it_arrived_in() {
    let router = emulator();
    let keys = pin_change_keys(&router, "TDES_2KEY").await;
    let attributes = emv_common("EMV_OPTION_A");
    let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_0").await;
    let base = pin_change_body(&keys, &attributes, "ISO_FORMAT_0", &block, MESSAGE_DATA);
    let answered = ok_data(&router, MAC_EMV_PIN_CHANGE_URI, &base).await;

    // The same PIN under ANOTHER PEK, through `TranslatePinData`: a different key, and so
    // a different block, carrying the one PIN.
    let other_pek = pin_encryption_key(&router, "TDES_3KEY").await;
    let translated = ok_data(
        &router,
        TRANSLATE_PIN_DATA_URI,
        &translate_pin_data_body(
            &keys.pek.arn,
            &other_pek.arn,
            "IsoFormat0",
            "IsoFormat0",
            &block,
        ),
    )
    .await;
    let other_block = string(&translated, "PinBlock").to_string();
    assert_ne!(
        other_block, block,
        "a translation under another key answers another block"
    );
    let body = with_member(
        &with_member(&base, "NewPinPekIdentifier", json!(other_pek.arn)),
        "NewEncryptedPinBlock",
        json!(other_block),
    );
    let under_other_pek = ok_data(&router, MAC_EMV_PIN_CHANGE_URI, &body).await;
    assert_eq!(
        script(&under_other_pek),
        script(&answered),
        "case another PEK: the script carries the PIN, not the block it arrived in, got \
         {under_other_pek}"
    );
    assert_eq!(
        string(&under_other_pek, "NewPinPekArn"),
        other_pek.arn,
        "each call reports the PEK it read the incoming block under, got {under_other_pek}"
    );

    // And through the alias form the modelled `KeyArnOrKeyAliasType` admits, which
    // resolves to the same key and answers that key's canonical ARN.
    let alias = "alias/data-plane-pin-change-smc";
    let (status, parsed) = control(
        &router,
        "CreateAlias",
        &json!({"AliasName": alias, "KeyArn": keys.confidentiality.arn}),
    )
    .await;
    assert_eq!(status, 200, "CreateAlias: expected 200, got {status} {parsed}");
    let by_alias = ok_data(
        &router,
        MAC_EMV_PIN_CHANGE_URI,
        &with_member(
            &base,
            "SecureMessagingConfidentialityKeyIdentifier",
            json!(alias),
        ),
    )
    .await;
    assert_eq!(
        (
            script(&by_alias),
            string(&by_alias, "SecureMessagingConfidentialityKeyArn").to_string()
        ),
        (script(&answered), keys.confidentiality.arn.clone()),
        "case an alias: expected the same script and the canonical key ARN, got {by_alias}"
    );
}

#[tokio::test]
async fn the_pin_block_layout_the_method_names_is_what_is_enciphered() {
    let router = emulator();
    let keys = pin_change_keys(&router, "TDES_2KEY").await;
    let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_0").await;
    // The table spans both modelled `EmvEncryptionMode` values and every pairing of the
    // modelled `PinBlockPaddingType` (NO_PADDING, ISO_IEC_7816_4) and
    // `PinBlockLengthPosition` (NONE, FRONT_OF_PIN_BLOCK) catalogs.
    assert_eq!(
        EMV_ENCRYPTION_MODE_VALUES
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        ["CBC", "ECB"].into_iter().collect::<BTreeSet<_>>(),
        "the mode table must span the modelled EmvEncryptionMode catalog, which is \
         {EMV_ENCRYPTION_MODE_VALUES:?}"
    );
    // (case, padding, length position, the enciphered block's length in hexadecimal
    // characters, or None where the pairing is refused)
    let layouts: &[(&str, &str, &str, Option<usize>)] = &[
        (
            "no padding at all",
            "NO_PADDING",
            "NONE",
            Some(ONE_CIPHER_BLOCK),
        ),
        (
            "the padded block",
            "ISO_IEC_7816_4",
            "NONE",
            Some(TWO_CIPHER_BLOCKS),
        ),
        (
            "the padded block with its length in front",
            "ISO_IEC_7816_4",
            "FRONT_OF_PIN_BLOCK",
            Some(TWO_CIPHER_BLOCKS),
        ),
        (
            // "If value is set to FRONT_OF_PIN_BLOCK, then PIN block padding type should
            // be ISO_IEC_7816_4" (`EmvCommonAttributes$PinBlockLengthPosition`).
            "a length in front of an unpadded block",
            "NO_PADDING",
            "FRONT_OF_PIN_BLOCK",
            None,
        ),
    ];
    // (the layout's case, the mode, the ciphertext it answered)
    let mut enciphered: Vec<(String, String, String)> = Vec::new();
    for (case, padding, length_position, characters) in layouts {
        for mode in EMV_ENCRYPTION_MODE_VALUES {
            let row_case = format!("{case}/{mode}");
            let attributes = emv_common_attributes(
                "EMV_OPTION_A",
                PIN_DATA_PAN,
                PAN_SEQUENCE_NUMBER,
                APPLICATION_CRYPTOGRAM,
                (mode, padding, length_position),
            );
            let body = pin_change_body(&keys, &attributes, "ISO_FORMAT_0", &block, MESSAGE_DATA);
            let (status, parsed) = data(&router, MAC_EMV_PIN_CHANGE_URI, &body).await;
            let Some(characters) = characters else {
                assert_eq!(
                    (status, error_code(&parsed).as_str()),
                    (400, "ValidationException"),
                    "case {row_case:?}: a length in front of an unpadded block is refused, got \
                     {status} {parsed}"
                );
                assert_eq!(
                    error_message(&parsed),
                    "PinBlockPaddingType must be ISO_IEC_7816_4 when PinBlockLengthPosition is \
                     FRONT_OF_PIN_BLOCK.",
                    "case {row_case:?}: expected the refusal to name both members, got {parsed}"
                );
                continue;
            };
            assert_eq!(
                status, 200,
                "case {row_case:?}: expected 200, got {status} {parsed}"
            );
            let (block_out, _) = script(&parsed);
            hex_of_length(&row_case, "EncryptedPinBlock", &block_out, *characters);
            // Each layout is enciphered as the method laid it out, so no two layouts in
            // one mode answer the same ciphertext.
            assert!(
                !enciphered
                    .iter()
                    .any(|(_, held_mode, held)| held_mode == mode && held == &block_out),
                "case {row_case:?}: expected a ciphertext no other layout answers, got \
                 {block_out}"
            );
            enciphered.push(((*case).to_string(), (*mode).to_string(), block_out));
        }
    }

    // The mode the method names is the mode that runs: a padded block is more than one
    // cipher block, so chaining it in CBC answers a different ciphertext from ECB, while
    // the single block an unpadded ISO format 2 field is comes out the same under both,
    // CBC starting from this service's own zero initialization vector.
    for (case, _, _, characters) in layouts {
        let Some(characters) = characters else {
            continue;
        };
        let of = |mode: &str| {
            enciphered
                .iter()
                .find(|(held_case, held_mode, _)| held_case == case && held_mode == mode)
                .map(|(_, _, held)| held.clone())
                .unwrap_or_else(|| panic!("case {case:?}: no ciphertext was recorded for {mode}"))
        };
        let one_block = *characters == ONE_CIPHER_BLOCK;
        assert_eq!(
            of("ECB") == of("CBC"),
            one_block,
            "case {case:?}: over {characters} characters, expected ECB and CBC to {}agree, got \
             {} and {}",
            if one_block { "" } else { "dis" },
            of("ECB"),
            of("CBC")
        );
    }
}

#[tokio::test]
async fn the_current_pin_the_method_names_is_combined_into_the_script() {
    let router = emulator();
    let keys = pin_change_keys(&router, "TDES_2KEY").await;
    let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_0").await;
    // The current PIN stored on the card, in a block of its own under a PEK of its own.
    let current_pek = pin_encryption_key(&router, "TDES_2KEY").await;
    let current_block = new_pin_block(&router, &current_pek.arn, "ISO_FORMAT_0").await;
    let visa = |current: Option<Value>| {
        let mut members = json!({
            "MajorKeyDerivationMode": "EMV_OPTION_A",
            "PrimaryAccountNumber": PIN_DATA_PAN,
            "PanSequenceNumber": PAN_SEQUENCE_NUMBER,
            "ApplicationTransactionCounter": TRANSACTION_COUNTER,
            "AuthorizationRequestKeyIdentifier": keys.authorization_request.arn,
        });
        if let (Some(current), Value::Object(target)) = (current, &mut members) {
            target.insert("CurrentPinAttributes".to_string(), current);
        }
        json!({"Visa": members})
    };
    let without = ok_data(
        &router,
        MAC_EMV_PIN_CHANGE_URI,
        &pin_change_body(&keys, &visa(None), "ISO_FORMAT_0", &block, MESSAGE_DATA),
    )
    .await;
    let with = ok_data(
        &router,
        MAC_EMV_PIN_CHANGE_URI,
        &pin_change_body(
            &keys,
            &visa(Some(json!({
                "CurrentPinPekIdentifier": current_pek.arn,
                "CurrentEncryptedPinBlock": current_block,
            }))),
            "ISO_FORMAT_0",
            &block,
            MESSAGE_DATA,
        ),
    )
    .await;
    // The card is sent the new PIN's block combined with the current PIN's, so naming the
    // current PIN changes the block the script carries and the MAC over it.
    let (combined, combined_mac) = script(&with);
    let (plain, plain_mac) = script(&without);
    assert_ne!(
        (combined.as_str(), combined_mac.as_str()),
        (plain.as_str(), plain_mac.as_str()),
        "case the current PIN: expected a script combining both blocks, got {with}"
    );
    hex_of_length(
        "the current PIN",
        "EncryptedPinBlock",
        &combined,
        ONE_CIPHER_BLOCK,
    );
    // And the PEK it was read under is reported beside the IMK-AC, which is where the
    // model carries it.
    let outputs = with
        .get("VisaAmexDerivationOutputs")
        .unwrap_or_else(|| panic!("expected VisaAmexDerivationOutputs in {with}"));
    assert_eq!(
        (
            string(outputs, "CurrentPinPekArn"),
            string(outputs, "CurrentPinPekKeyCheckValue")
        ),
        (
            current_pek.arn.as_str(),
            current_pek.key_check_value.as_str()
        ),
        "case the current PIN: expected the PEK the current block was read under, got {with}"
    );
    assert!(
        without
            .get("VisaAmexDerivationOutputs")
            .and_then(|outputs| outputs.get("CurrentPinPekArn"))
            .is_none(),
        "case no current PIN: expected no current PEK reported, got {without}"
    );
}

#[tokio::test]
async fn the_keys_the_script_is_built_from_are_judged_by_usage_and_modes() {
    let router = emulator();
    let keys = pin_change_keys(&router, "TDES_2KEY").await;
    let block = new_pin_block(&router, &keys.pek.arn, "ISO_FORMAT_0").await;
    // A key of another usage, and keys missing the mode of use each is put to.
    let data_encryption =
        create_key(&router, "TDES_2KEY", USAGE_DATA_ENCRYPTION, encrypt_decrypt()).await;
    let underived_integrity =
        create_key(&router, "TDES_2KEY", USAGE_EMV_INTEGRITY, generate_verify()).await;
    let write_only_pek = create_key(
        &router,
        "TDES_2KEY",
        USAGE_PIN_ENCRYPTION,
        json!({"Encrypt": true}),
    )
    .await;
    let absent = "arn:aws:payment-cryptography:us-west-2:000000000000:key/abcdefghijklmnop";
    let usage_refusal =
        |arn: &str| format!("KeyUsage of the input key {arn} is invalid for the operation.");
    let mode_refusal =
        |arn: &str, mode: &str| format!("The KeyModesOfUse of key {arn} do not include {mode}.");
    // (case, the member to replace, the identifier it carries, the status, the error code,
    // the sentence the refusal states)
    let rows: Vec<(&str, &str, String, u16, &str, String)> = vec![
        (
            // The recorded case: exchanging the two secure messaging master keys names the
            // first of them the model lists, which is the integrity one.
            "the two secure messaging keys exchanged",
            "SecureMessagingIntegrityKeyIdentifier",
            keys.confidentiality.arn.clone(),
            400,
            "ValidationException",
            usage_refusal(&keys.confidentiality.arn),
        ),
        (
            "a data encryption key as the confidentiality master key",
            "SecureMessagingConfidentialityKeyIdentifier",
            data_encryption.arn.clone(),
            400,
            "ValidationException",
            usage_refusal(&data_encryption.arn),
        ),
        (
            "an issuer master key as the PEK",
            "NewPinPekIdentifier",
            keys.confidentiality.arn.clone(),
            400,
            "ValidationException",
            usage_refusal(&keys.confidentiality.arn),
        ),
        (
            "an integrity master key that derives nothing",
            "SecureMessagingIntegrityKeyIdentifier",
            underived_integrity.arn.clone(),
            400,
            "ValidationException",
            mode_refusal(&underived_integrity.arn, "DeriveKey"),
        ),
        (
            "a PEK that cannot read a block",
            "NewPinPekIdentifier",
            write_only_pek.arn.clone(),
            400,
            "ValidationException",
            mode_refusal(&write_only_pek.arn, "Decrypt"),
        ),
        (
            "an identifier that names no key",
            "SecureMessagingConfidentialityKeyIdentifier",
            absent.to_string(),
            404,
            "ResourceNotFoundException",
            String::new(),
        ),
    ];
    let attributes = emv_common("EMV_OPTION_A");
    let base = pin_change_body(&keys, &attributes, "ISO_FORMAT_0", &block, MESSAGE_DATA);
    for (case, member, identifier, status, code, message) in rows {
        let body = with_member(&base, member, json!(identifier));
        let (reached, parsed) = data(&router, MAC_EMV_PIN_CHANGE_URI, &body).await;
        assert_eq!(
            (reached, error_code(&parsed).as_str()),
            (status, code),
            "case {case:?}: expected {status} {code}, got {reached} {parsed}"
        );
        if !message.is_empty() {
            assert_eq!(
                error_message(&parsed),
                message,
                "case {case:?}: expected the refusal to say {message:?}, got {parsed}"
            );
        }
    }

    // The issuer master key for cryptograms the Amex and Visa methods name is judged the
    // same way, inside the attribute set that names it.
    let visa = json!({"Visa": {
        "MajorKeyDerivationMode": "EMV_OPTION_A",
        "PrimaryAccountNumber": PIN_DATA_PAN,
        "PanSequenceNumber": PAN_SEQUENCE_NUMBER,
        "ApplicationTransactionCounter": TRANSACTION_COUNTER,
        "AuthorizationRequestKeyIdentifier": keys.confidentiality.arn,
    }});
    let (status, parsed) = data(
        &router,
        MAC_EMV_PIN_CHANGE_URI,
        &pin_change_body(&keys, &visa, "ISO_FORMAT_0", &block, MESSAGE_DATA),
    )
    .await;
    assert_eq!(
        (status, error_code(&parsed).as_str(), error_message(&parsed)),
        (
            400,
            "ValidationException",
            usage_refusal(&keys.confidentiality.arn).as_str()
        ),
        "case a confidentiality key as the IMK-AC: expected the usage refusal, got {status} \
         {parsed}"
    );
}
