// SPDX-License-Identifier: CC0-1.0

//! The AS2805 node-to-node KEK validation of this data plane, end to end over the wire:
//! `GenerateAs2805KekValidation`.
//!
//! A child module of the `data_protection` suite, which owns the emulator and the
//! control-plane helpers these cases drive, so a KEK minted here is one `CreateKey`
//! stored and the key material behind every answer is that service's own.
//!
//! The rule under test: the random key receive is the INVERSE of the random key send
//! under the named variant of the sending KEK, so a validation RESPONSE to the random
//! key send of a validation REQUEST recomputes exactly the random key receive that
//! request answered with — which is the comparison the initiating node makes — and the
//! random key itself is drawn per request, so no two requests challenge a partner with
//! the same value. Each case is one row of a table spanning the class the rule
//! generalises over: every modelled `RandomKeySendVariantMask`, every
//! `RandomKeyMaxLength`, every random key length the modelled `As2805RandomKeyMaterial`
//! carries, both a Triple DES and an AES key encrypting key, and the whole
//! `SymmetricKeyAlgorithm` catalog as the key the two nodes are establishing.

use super::*;

use service_com_amazonaws_paymentcryptographydata_paymentcryptographydataplane::ops::types::{
    RANDOM_KEY_MAX_LENGTH_VALUES, RANDOM_KEY_SEND_VARIANT_MASK_VALUES,
    SYMMETRIC_KEY_ALGORITHM_VALUES,
};

/// `POST /as2805kekvalidation/generate`, the URI the model binds
/// `GenerateAs2805KekValidation` to. The identifier travels in the BODY, so there is no
/// label to encode.
const AS2805_KEK_VALIDATION_URI: &str = "/as2805kekvalidation/generate";

/// The `KeyUsage` a key encrypting key carries, from the control plane's modelled
/// `KeyUsage`: the KEK the AS2805 node-to-node initialization exchanges session keys
/// under.
const USAGE_KEY_ENCRYPTION: &str = "TR31_K0_KEY_ENCRYPTION_KEY";

/// Modes of use a KEK is provisioned with: it wraps and unwraps the session keys that
/// are exchanged under it.
fn wrap_unwrap() -> Value {
    json!({"Wrap": true, "Unwrap": true})
}

/// The `GenerateAs2805KekValidation` body of one KEK validation REQUEST.
fn kek_validation_request_body(
    identifier: &str,
    derive_key_algorithm: &str,
    random_key_max_length: Option<&str>,
    variant_mask: &str,
) -> Value {
    let mut request = json!({"DeriveKeyAlgorithm": derive_key_algorithm});
    if let (Some(maximum), Value::Object(target)) = (random_key_max_length, &mut request) {
        target.insert("RandomKeyMaxLength".to_string(), json!(maximum));
    }
    json!({
        "KeyIdentifier": identifier,
        "KekValidationType": {"KekValidationRequest": request},
        "RandomKeySendVariantMask": variant_mask,
    })
}

/// The body of one KEK validation RESPONSE to the random key send `random_key_send`.
fn kek_validation_response_body(
    identifier: &str,
    random_key_send: &str,
    variant_mask: &str,
) -> Value {
    json!({
        "KeyIdentifier": identifier,
        "KekValidationType": {"KekValidationResponse": {"RandomKeySend": random_key_send}},
        "RandomKeySendVariantMask": variant_mask,
    })
}

/// One row of the KEK validation table: the KEK the exchange runs under, the key the
/// two nodes are establishing, the maximum random key length the request names, and how
/// many BYTES of random key that combination exchanges.
struct KekRow {
    case: &'static str,
    key_algorithm: &'static str,
    derive_key_algorithm: &'static str,
    random_key_max_length: Option<&'static str>,
    random_key_bytes: usize,
}

/// The combinations one KEK validation is exchanged over: every random key length the
/// modelled `As2805RandomKeyMaterial` carries (one, two and three key components),
/// every `RandomKeyMaxLength`, a cap above and a cap at the established key's own
/// length, and both a Triple DES and an AES key encrypting key.
fn kek_rows() -> Vec<KekRow> {
    vec![
        KekRow {
            case: "a double length key under a double length KEK",
            key_algorithm: "TDES_2KEY",
            derive_key_algorithm: "TDES_2KEY",
            random_key_max_length: None,
            random_key_bytes: 16,
        },
        KekRow {
            case: "a triple length key under a triple length KEK",
            key_algorithm: "TDES_3KEY",
            derive_key_algorithm: "TDES_3KEY",
            random_key_max_length: None,
            random_key_bytes: 24,
        },
        KekRow {
            case: "a single component random key",
            key_algorithm: "TDES_2KEY",
            derive_key_algorithm: "TDES_2KEY",
            random_key_max_length: Some("BYTES_8"),
            random_key_bytes: 8,
        },
        KekRow {
            case: "a maximum above the established key's length",
            key_algorithm: "TDES_3KEY",
            derive_key_algorithm: "TDES_2KEY",
            random_key_max_length: Some("BYTES_24"),
            random_key_bytes: 16,
        },
        KekRow {
            case: "a maximum at the established key's length",
            key_algorithm: "TDES_2KEY",
            derive_key_algorithm: "AES_128",
            random_key_max_length: Some("BYTES_16"),
            random_key_bytes: 16,
        },
        KekRow {
            case: "an AES key encrypting key",
            key_algorithm: "AES_256",
            derive_key_algorithm: "AES_128",
            random_key_max_length: None,
            random_key_bytes: 16,
        },
        KekRow {
            case: "a 192-bit key under a Triple DES KEK",
            key_algorithm: "TDES_3KEY",
            derive_key_algorithm: "AES_192",
            random_key_max_length: None,
            random_key_bytes: 24,
        },
    ]
}

/// Whether `value` is the uppercase hex the modelled `As2805RandomKeyMaterial` admits,
/// of `bytes` bytes.
fn is_random_key_material(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2
        && value
            .chars()
            .all(|character| character.is_ascii_digit() || ('A'..='F').contains(&character))
}

#[tokio::test]
async fn a_kek_validation_response_answers_the_random_key_receive_of_its_request() {
    let router = emulator();
    // The table spans the whole modelled `RandomKeySendVariantMask` catalog, so a value
    // the model gains later fails this assertion rather than going untested.
    let masks: Vec<&str> = RANDOM_KEY_SEND_VARIANT_MASK_VALUES.to_vec();
    assert_eq!(
        masks.iter().copied().collect::<BTreeSet<_>>(),
        ["VARIANT_MASK_82", "VARIANT_MASK_82C0"]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "the variant table must span the modelled RandomKeySendVariantMask catalog, \
         which is {masks:?}"
    );
    // …and over every modelled `RandomKeyMaxLength`, beside the request that names none.
    let capped: BTreeSet<&str> = kek_rows()
        .iter()
        .filter_map(|row| row.random_key_max_length)
        .collect();
    assert_eq!(
        capped,
        RANDOM_KEY_MAX_LENGTH_VALUES.iter().copied().collect::<BTreeSet<_>>(),
        "the table must name every modelled RandomKeyMaxLength, it names {capped:?}"
    );

    for row in kek_rows() {
        let key = create_key(
            &router,
            row.key_algorithm,
            USAGE_KEY_ENCRYPTION,
            wrap_unwrap(),
        )
        .await;
        for mask in &masks {
            let case = format!("{} under {mask}", row.case);
            let requested = ok_data(
                &router,
                AS2805_KEK_VALIDATION_URI,
                &kek_validation_request_body(
                    &key.arn,
                    row.derive_key_algorithm,
                    row.random_key_max_length,
                    mask,
                ),
            )
            .await;
            // The key the exchange ran under is the one the control plane holds, and the
            // check value is that key's own.
            assert_eq!(
                string(&requested, "KeyArn"),
                key.arn,
                "case {case}: expected the canonical key ARN, got {requested:?}"
            );
            assert_eq!(
                string(&requested, "KeyCheckValue"),
                key.key_check_value,
                "case {case}: expected the key's own check value, got {requested:?}"
            );
            let sent = string(&requested, "RandomKeySend").to_string();
            let received = string(&requested, "RandomKeyReceive").to_string();
            for (member, value) in [("RandomKeySend", &sent), ("RandomKeyReceive", &received)] {
                assert!(
                    is_random_key_material(value, row.random_key_bytes),
                    "case {case}: expected {member} to be {} bytes of hex, got {value:?}",
                    row.random_key_bytes
                );
            }
            assert_ne!(
                sent, received,
                "case {case}: the random key receive is the INVERSE of the random key \
                 send, so the two cannot be equal: {requested:?}"
            );

            // The partner node's half: the response to this random key send recomputes
            // the very random key receive the request answered with, which is the
            // comparison the initiating node makes.
            let answered = ok_data(
                &router,
                AS2805_KEK_VALIDATION_URI,
                &kek_validation_response_body(&key.arn, &sent, mask),
            )
            .await;
            assert_eq!(
                string(&answered, "RandomKeySend"),
                sent,
                "case {case}: a response states the random key send it answers, got \
                 {answered:?}"
            );
            assert_eq!(
                string(&answered, "RandomKeyReceive"),
                received,
                "case {case}: expected the response to recompute the request's random key \
                 receive, got {answered:?}"
            );

            // The other variant mask is a different key, so it answers a different
            // random key receive for the same random key send.
            let other = masks
                .iter()
                .find(|other| *other != mask)
                .expect("the catalog carries more than one variant mask");
            let crossed = ok_data(
                &router,
                AS2805_KEK_VALIDATION_URI,
                &kek_validation_response_body(&key.arn, &sent, other),
            )
            .await;
            assert_ne!(
                string(&crossed, "RandomKeyReceive"),
                received,
                "case {case}: {other} is a different key variant, so it cannot answer the \
                 same random key receive: {crossed:?}"
            );
        }
    }
}

#[tokio::test]
async fn each_kek_validation_request_draws_its_own_random_key() {
    let router = emulator();
    let key = create_key(&router, "TDES_2KEY", USAGE_KEY_ENCRYPTION, wrap_unwrap()).await;
    let alias = "alias/as2805-sending-kek";
    let (status, parsed) = control(
        &router,
        "CreateAlias",
        &json!({"AliasName": alias, "KeyArn": key.arn}),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateAlias for the KEK: expected 200, got {status} {parsed}"
    );
    let mut drawn = BTreeSet::new();
    // Addressed by its ARN and by an alias bound to it: both reach the one key, and
    // every call draws a random key of its own.
    for identifier in [key.arn.as_str(), alias] {
        for attempt in 0..3 {
            let answered = ok_data(
                &router,
                AS2805_KEK_VALIDATION_URI,
                &kek_validation_request_body(identifier, "TDES_2KEY", None, "VARIANT_MASK_82"),
            )
            .await;
            assert_eq!(
                string(&answered, "KeyArn"),
                key.arn,
                "case {identifier} #{attempt}: an alias must answer the canonical key ARN, \
                 got {answered:?}"
            );
            drawn.insert(string(&answered, "RandomKeySend").to_string());
        }
    }
    assert_eq!(
        drawn.len(),
        6,
        "expected six requests to draw six different random keys, got {} distinct \
         values",
        drawn.len()
    );
}

#[tokio::test]
async fn every_modelled_symmetric_key_algorithm_is_exchanged_or_refused() {
    let router = emulator();
    let kek = create_key(&router, "TDES_3KEY", USAGE_KEY_ENCRYPTION, wrap_unwrap()).await;
    // Source: the modelled `SymmetricKeyAlgorithm`, which is what
    // `KekValidationRequest$DeriveKeyAlgorithm` targets. A random key stands in for the
    // key being established, so only an algorithm whose key is one, two or three
    // components long — the lengths `As2805RandomKeyMaterial` carries — is exchanged.
    let exchanged: BTreeSet<&str> = ["TDES_2KEY", "TDES_3KEY", "AES_128", "AES_192"]
        .into_iter()
        .collect();
    for algorithm in SYMMETRIC_KEY_ALGORITHM_VALUES {
        let (status, parsed) = data(
            &router,
            AS2805_KEK_VALIDATION_URI,
            &kek_validation_request_body(&kek.arn, algorithm, None, "VARIANT_MASK_82C0"),
        )
        .await;
        if exchanged.contains(algorithm) {
            assert_eq!(
                status, 200,
                "case {algorithm}: expected 200, got {status} {parsed}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "ValidationException"),
            "case {algorithm}: a key this exchange cannot carry must be refused, got \
             {status} {parsed}"
        );
        assert!(
            error_message(&parsed).contains(algorithm),
            "case {algorithm}: the refusal must name the algorithm it refused, got {}",
            error_message(&parsed)
        );
    }
}

#[tokio::test]
async fn a_kek_validation_states_every_request_it_cannot_serve() {
    let router = emulator();
    let data_key = create_key(
        &router,
        "TDES_2KEY",
        USAGE_DATA_ENCRYPTION,
        encrypt_decrypt(),
    )
    .await;
    let hmac_kek = create_key(
        &router,
        "HMAC_SHA256",
        USAGE_KEY_ENCRYPTION,
        wrap_unwrap(),
    )
    .await;
    let aes_kek = create_key(&router, "AES_128", USAGE_KEY_ENCRYPTION, wrap_unwrap()).await;
    let account = data_key
        .arn
        .split(':')
        .nth(4)
        .expect("the account segment of a key ARN")
        .to_string();
    // (case, the request, the status and code it is refused with, the message it states)
    let rows: Vec<(&str, Value, u16, &str, String)> = vec![
        (
            "a key created for something other than key encryption",
            kek_validation_request_body(&data_key.arn, "TDES_2KEY", None, "VARIANT_MASK_82"),
            400,
            "ValidationException",
            format!(
                "KeyUsage of the input key {} is invalid for the operation.",
                data_key.arn
            ),
        ),
        (
            "an alias no key is bound to",
            kek_validation_request_body(
                "alias/as2805-absent",
                "TDES_2KEY",
                None,
                "VARIANT_MASK_82",
            ),
            404,
            "ResourceNotFoundException",
            String::new(),
        ),
        (
            "a KEK whose algorithm keys no block cipher",
            kek_validation_request_body(&hmac_kek.arn, "TDES_2KEY", None, "VARIANT_MASK_82"),
            400,
            "ValidationException",
            "KeyAlgorithm HMAC_SHA256 is not valid for AS2805 KEK validation.".to_string(),
        ),
        (
            "a random key shorter than the KEK's own cipher block",
            kek_validation_request_body(
                &aes_kek.arn,
                "TDES_2KEY",
                Some("BYTES_8"),
                "VARIANT_MASK_82",
            ),
            400,
            "ValidationException",
            "A random key for AS2805 KEK validation under KeyAlgorithm AES_128 must be a \
             multiple of 32 hexadecimal characters."
                .to_string(),
        ),
        (
            "an incoming random key that is not whole blocks of the KEK",
            kek_validation_response_body(&aes_kek.arn, "0011223344556677", "VARIANT_MASK_82"),
            400,
            "ValidationException",
            "A random key for AS2805 KEK validation under KeyAlgorithm AES_128 must be a \
             multiple of 32 hexadecimal characters."
                .to_string(),
        ),
    ];
    for (case, body, status, code, message) in rows {
        let (answered, parsed) = data(&router, AS2805_KEK_VALIDATION_URI, &body).await;
        assert_eq!(
            (answered, error_code(&parsed).as_str()),
            (status, code),
            "case {case:?}: expected {status} {code}, got {answered} {parsed}"
        );
        if !message.is_empty() {
            assert_eq!(
                error_message(&parsed),
                message,
                "case {case:?}: expected the refusal to state {message:?}, got {parsed}"
            );
        }
    }
    // The alias names no key, and the refusal names the missing resource under the
    // account that would hold that alias.
    let (status, parsed) = data(
        &router,
        AS2805_KEK_VALIDATION_URI,
        &kek_validation_request_body("alias/as2805-absent", "TDES_2KEY", None, "VARIANT_MASK_82"),
    )
    .await;
    assert_eq!(
        (status, string(&parsed, "ResourceId")),
        (404, format!("{account}/alias/as2805-absent").as_str()),
        "expected the refusal to name the account-qualified alias, got {parsed}"
    );
}
