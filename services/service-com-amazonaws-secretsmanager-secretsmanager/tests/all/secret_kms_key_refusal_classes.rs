// SPDX-License-Identifier: CC0-1.0

//! WHICH error class a write under a customer managed KMS key is refused with, when
//! the key cannot be used.
//!
//! The rule these tables assert: a KMS refusal is classified by WHY the key could not
//! be used, which is the error code KMS answered under, and not collapsed into one
//! class —
//!
//! * a `KmsKeyId` the request NAMED that resolves to no key is a fault of the value
//!   sent, so the call is refused `InvalidParameterException` ("The parameter name or
//!   value is invalid.", this service's Smithy model) carrying this service's clause
//!   for an invalid KMS key and the KMS refusal that says what is wrong with the
//!   identifier;
//! * a key that EXISTS and will not perform the cryptographic operation is refused under
//!   the class AWS words that KIND of key failure with, carrying AWS's own message for it:
//!   a DISABLED key is a fault of the parameter too, worded by AWS itself; a key whose TYPE
//!   performs no such operation in any state is an `InvalidRequestException` carrying KMS's
//!   own sentence; and any other unusable state is a prerequisite of the call the account
//!   did not complete, so it is `PreconditionNotMetException` carrying the sentence KMS
//!   worded for that state;
//! * nothing is stored or changed either way, and the identical call succeeds once the
//!   caller puts right what its class named — a key that exists, or a key brought back into
//!   a state that encrypts.
//!
//! The rows span what the rule generalises over rather than one recorded request: the
//! FORM the unresolvable identifier takes (a key ARN, a bare key id, a multi-Region
//! key id, an alias, a value that is no key identifier at all), the member the value
//! travels in, whether the call carries a value at all — the key a request names is
//! resolved for its own sake, not only to seal something — the key the secret is
//! already on, the KIND of key failure, and the OPERATION that names the key
//! (`CreateSecret`, `UpdateSecret`).
//!
//! KMS is mounted beside Secrets Manager on ONE engine, so every key below is a real
//! key minted through KMS's own operations and every state change is made through
//! them too.

use serde_json::{json, Map, Value};

use crate::secret_kms_key_state::{create_body, version_count, Emulator, DISABLED_KEY_SENTENCE};
use crate::secret_lifecycle::ValueCase;

/// The region every request in this suite signs for, which is the one the keys below
/// are minted in: Secrets Manager calls the key in the Region the request was
/// addressed to.
const REGION: &str = "us-west-2";

/// How a refusal of the KEY A REQUEST NAMED introduces the KMS refusal it relays: this
/// service states that the KMS key the request carried is not a valid one, and then
/// relays the answer KMS gave about that identifier.
const INVALID_KEY_SENTENCE: &str = "The operation failed because of an invalid KMS key:";

/// What the relayed clause states about the wrapped KMS refusal beside its message:
/// the service that answered and the status its class is answered with, before the
/// code it was stated under.
const RELAY_FIELDS: &str = "(Service: AWSKMS; Status Code: 400; Error Code: ";

/// How the relayed clause ends: the identifier of the answer it relays, then the proxy
/// field, which no in-process answer came through.
const RELAY_TAIL: &str = "; Proxy: null)";

/// The code KMS answers an identifier that resolves to no key under: "The request was
/// rejected because the specified entity or resource could not be found"
/// (`NotFoundException`, the KMS model), which every cryptographic operation models.
const KEY_NOT_FOUND_CODE: &str = "NotFoundException";

/// What this service answers a read of a secret it does not hold, which is what a
/// refused create must leave behind.
const SECRET_NOT_FOUND_MESSAGE: &str = "Secrets Manager can't find the specified secret.";

/// One row of the identifier table: a `KmsKeyId` in a form KMS accepts that resolves
/// to no key at this endpoint, and the phrase KMS's own refusal of that form carries.
struct UnresolvableKey {
    case: &'static str,
    /// Built per row, because a key ARN names the account the endpoint answers for.
    identifier: String,
    /// The wording KMS answers this FORM with: a well-formed key id is reported by the
    /// key ARN it would have, an alias by its own ARN, and a value that is no key
    /// identifier by the value itself.
    kms_phrase: String,
}

/// The identifier forms a `KmsKeyId` can take while naming no key: "the ARN, key ID,
/// or alias of the KMS key" (`CreateSecretRequest$KmsKeyId`, this service's Smithy
/// model), each in a spelling KMS parses and resolves to nothing.
fn unresolvable_keys() -> Vec<UnresolvableKey> {
    let account = engine::EMULATOR_ACCOUNT_ID;
    // A key id of the two forms KMS issues — the hyphenated UUID of a single-Region
    // key and the `mrk-` form of a multi-Region one — that no CreateKey here minted.
    let single_region = "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d";
    let multi_region = "mrk-0123456789abcdef0123456789abcdef";
    vec![
        UnresolvableKey {
            case: "a key ARN for a key id nothing was minted under",
            identifier: format!("arn:aws:kms:{REGION}:{account}:key/{single_region}"),
            kms_phrase: format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/{single_region}' does not exist"
            ),
        },
        UnresolvableKey {
            case: "the all-zero key id, as an ARN",
            identifier: format!(
                "arn:aws:kms:{REGION}:{account}:key/00000000-0000-0000-0000-000000000000"
            ),
            kms_phrase: format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/\
                 00000000-0000-0000-0000-000000000000' does not exist"
            ),
        },
        UnresolvableKey {
            case: "a bare key id nothing was minted under",
            identifier: single_region.to_string(),
            kms_phrase: format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/{single_region}' does not exist"
            ),
        },
        UnresolvableKey {
            case: "a multi-Region key id nothing was minted under",
            identifier: multi_region.to_string(),
            kms_phrase: format!(
                "Key 'arn:aws:kms:{REGION}:{account}:key/{multi_region}' does not exist"
            ),
        },
        UnresolvableKey {
            case: "an alias no key carries",
            identifier: "alias/no-key-carries-this".to_string(),
            kms_phrase: format!(
                "Alias arn:aws:kms:{REGION}:{account}:alias/no-key-carries-this is not found."
            ),
        },
        UnresolvableKey {
            case: "an alias ARN no key carries",
            identifier: format!("arn:aws:kms:{REGION}:{account}:alias/no-key-carries-this"),
            kms_phrase: format!(
                "Alias arn:aws:kms:{REGION}:{account}:alias/no-key-carries-this is not found."
            ),
        },
        UnresolvableKey {
            case: "a value that is no key identifier at all",
            identifier: "not-a-key-identifier".to_string(),
            kms_phrase: "Invalid keyId 'not-a-key-identifier'".to_string(),
        },
    ]
}

/// The value table: the member a caller stores the value in, which the key is asked
/// about the same way for.
fn value_cases() -> Vec<ValueCase> {
    vec![
        ValueCase::string("a string value", "s3cr3t"),
        ValueCase::binary("a binary value", vec![0x01, 0x02, 0x03, 0xff]),
    ]
}

/// Assert a refusal is worded as this class is: this service's own clause, then the
/// wrapped KMS refusal — the message KMS stated, the code it stated it under, and the
/// fields that name the answer it came from.
fn assert_relays_kms(message: &str, sentence: &str, kms_code: &str, kms_phrase: &str, case: &str) {
    assert!(
        message.starts_with(sentence),
        "case {case:?}: expected the message to start {sentence:?}, got {message:?}"
    );
    let clause = format!("{RELAY_FIELDS}{kms_code}; Request ID: ");
    assert!(
        message.contains(&clause),
        "case {case:?}: expected the relayed clause {clause:?} in the message, got {message:?}"
    );
    assert!(
        message.contains(kms_phrase),
        "case {case:?}: expected the wrapped KMS refusal {kms_phrase:?} in the message, got \
         {message:?}"
    );
    // The clause ends with the identifier of the answer it relays, which is one
    // answer's own value and so is checked by its FORM: a non-empty identifier, and
    // nothing of the clause's own punctuation inside it.
    let request_id = message
        .split_once(&clause)
        .and_then(|(_, tail)| tail.strip_suffix(RELAY_TAIL))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the message to end {RELAY_TAIL:?}, got {message:?}")
        });
    assert!(
        !request_id.is_empty() && !request_id.contains(';') && !request_id.contains(' '),
        "case {case:?}: expected the relayed answer's identifier, got {request_id:?} in \
         {message:?}"
    );
}

/// Assert this service holds no secret under `name`, which is what a refused create
/// leaves behind.
async fn assert_no_secret(emulator: &Emulator, name: &str, case: &str) {
    let (status, parsed) = emulator
        .sm("DescribeSecret", &json!({"SecretId": name}))
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the refused create to store nothing, got {status} with {parsed}"
    );
    assert_eq!(
        parsed["__type"]
            .as_str()
            .and_then(|raw| raw.split('#').next_back()),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected the refused create to store nothing, got {parsed}"
    );
    assert_eq!(
        parsed["Message"].as_str().or(parsed["message"].as_str()),
        Some(SECRET_NOT_FOUND_MESSAGE),
        "case {case:?}: expected this service's own sentence for a secret it does not hold, \
         got {parsed}"
    );
}

#[tokio::test]
async fn a_create_naming_a_key_that_resolves_to_nothing_is_an_invalid_parameter() {
    for (form_index, key) in unresolvable_keys().iter().enumerate() {
        for (index, value) in value_cases().iter().enumerate() {
            let emulator = Emulator::new();
            let case = format!("{}, {}", key.case, value.label);
            let name = format!("unresolvable-{form_index}-{index}");

            let (code, message) = emulator
                .sm_err(
                    "CreateSecret",
                    &create_body(&name, Some(&key.identifier), value),
                    &case,
                )
                .await;
            assert_eq!(
                code, "InvalidParameterException",
                "case {case:?}: expected InvalidParameterException, got {code} with {message:?}"
            );
            assert_relays_kms(
                &message,
                INVALID_KEY_SENTENCE,
                KEY_NOT_FOUND_CODE,
                &key.kms_phrase,
                &case,
            );
            assert_no_secret(&emulator, &name, &case).await;

            // The refusal is about the key that create named and nothing else: the
            // same name, created without naming a key, is stored and reads back.
            let managed_case = format!("{case}, on the service-managed key");
            let created = emulator
                .sm_ok("CreateSecret", &create_body(&name, None, value), &managed_case)
                .await;
            let described = emulator
                .sm_ok(
                    "DescribeSecret",
                    &json!({"SecretId": created["ARN"].as_str().unwrap_or_default()}),
                    &managed_case,
                )
                .await;
            assert_eq!(
                described["Name"].as_str(),
                Some(name.as_str()),
                "case {managed_case:?}: expected the stored secret to report its name, got \
                 {described}"
            );
            let read = emulator
                .sm_ok("GetSecretValue", &json!({"SecretId": name}), &managed_case)
                .await;
            value.assert_round_trip(&read, &managed_case);
        }
    }
}

#[tokio::test]
async fn the_class_of_a_create_refusal_follows_the_kind_of_key_failure() {
    // Each row is a KIND of key failure of a key the create NAMED, made through KMS's own
    // operations, with the class AWS answers that kind under and the message it words for
    // it — fixed text for the one key state AWS states itself, and the sentence KMS worded
    // for the key otherwise. The tables below span the same classes over the identifier
    // forms and over `UpdateSecret`.
    //
    // A disabled key is a fault of the parameter the request carried; any other unusable
    // state is a prerequisite of the create the account did not complete.
    let rows: &[(&str, &str, Value, &str, Option<&str>)] = &[
        (
            "the key is disabled",
            "DisableKey",
            json!({}),
            "InvalidParameterException",
            None,
        ),
        (
            "the key is pending deletion",
            "ScheduleKeyDeletion",
            json!({"PendingWindowInDays": 7}),
            "PreconditionNotMetException",
            Some("is pending deletion."),
        ),
    ];

    let value = ValueCase::string("a string value", "v1");
    for (index, (case, operation, extra, expected_code, kms_phrase)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let (key_arn, _) = emulator.create_key(case).await;
        let mut request = Map::new();
        request.insert("KeyId".to_string(), json!(key_arn));
        if let Value::Object(members) = extra.clone() {
            request.extend(members);
        }
        emulator
            .kms_ok(operation, &Value::Object(request), case)
            .await;

        let name = format!("kind-{index}");
        let (code, message) = emulator
            .sm_err(
                "CreateSecret",
                &create_body(&name, Some(&key_arn), &value),
                case,
            )
            .await;
        assert_eq!(
            &code, expected_code,
            "case {case:?}: expected {expected_code}, got {code} with {message:?}"
        );
        // Where AWS reports what the KEY could not do, the message is the sentence KMS
        // worded for it — the key by its ARN and the state it is in — carried as KMS worded
        // it; where AWS words the refusal itself, it is that fixed text.
        let expected_message = match kms_phrase {
            Some(phrase) => format!("{key_arn} {phrase}"),
            None => DISABLED_KEY_SENTENCE.to_string(),
        };
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected AWS's message {expected_message:?}, got {message:?}"
        );
        assert_no_secret(&emulator, &name, case).await;
    }

    // And the same create under a key nothing is wrong with is stored: the rows above
    // are the key's own failure and nothing else.
    let emulator = Emulator::new();
    let usable_case = "the key is usable";
    let (key_arn, _) = emulator.create_key(usable_case).await;
    emulator
        .sm_ok(
            "CreateSecret",
            &create_body("kind-usable", Some(&key_arn), &value),
            usable_case,
        )
        .await;
    let read = emulator
        .sm_ok(
            "GetSecretValue",
            &json!({"SecretId": "kind-usable"}),
            usable_case,
        )
        .await;
    value.assert_round_trip(&read, usable_case);
}

#[tokio::test]
async fn the_identical_create_succeeds_once_the_key_is_prepared() {
    // The two ways a caller puts right what each class named: a key that exists for
    // the invalid identifier, and a key restored to a state that encrypts for the
    // unmet prerequisite.
    let value = ValueCase::string("a string value", "v1");
    for (index, pending_deletion) in [false, true].into_iter().enumerate() {
        let emulator = Emulator::new();
        let case = if pending_deletion {
            "a key whose scheduled deletion is cancelled"
        } else {
            "an identifier only a minted key makes resolvable"
        };
        let (key_arn, key_id) = emulator.create_key(case).await;
        let name = format!("prepared-{index}");

        if pending_deletion {
            emulator
                .kms_ok(
                    "ScheduleKeyDeletion",
                    &json!({"KeyId": &key_arn, "PendingWindowInDays": 7}),
                    case,
                )
                .await;
            let (code, message) = emulator
                .sm_err(
                    "CreateSecret",
                    &create_body(&name, Some(&key_arn), &value),
                    case,
                )
                .await;
            assert_eq!(
                code, "PreconditionNotMetException",
                "case {case:?}: expected PreconditionNotMetException, got {code} with {message:?}"
            );
            assert_no_secret(&emulator, &name, case).await;
            emulator
                .kms_ok("CancelKeyDeletion", &json!({"KeyId": &key_arn}), case)
                .await;
            emulator
                .kms_ok("EnableKey", &json!({"KeyId": &key_arn}), case)
                .await;
        } else {
            // An alias that carries no key yet names no key: the create is refused for
            // the identifier it carried, and the identical create is stored once the
            // alias points at a key.
            let alias = format!("alias/prepared-{index}");
            let (code, message) = emulator
                .sm_err(
                    "CreateSecret",
                    &create_body(&name, Some(&alias), &value),
                    case,
                )
                .await;
            assert_eq!(
                code, "InvalidParameterException",
                "case {case:?}: expected InvalidParameterException, got {code} with {message:?}"
            );
            assert_no_secret(&emulator, &name, case).await;
            emulator
                .kms_ok(
                    "CreateAlias",
                    &json!({"AliasName": &alias, "TargetKeyId": &key_id}),
                    case,
                )
                .await;
            let created = emulator
                .sm_ok(
                    "CreateSecret",
                    &create_body(&name, Some(&alias), &value),
                    case,
                )
                .await;
            let read = emulator
                .sm_ok(
                    "GetSecretValue",
                    &json!({"SecretId": created["ARN"].as_str().unwrap_or_default()}),
                    case,
                )
                .await;
            value.assert_round_trip(&read, case);
            continue;
        }

        let created = emulator
            .sm_ok(
                "CreateSecret",
                &create_body(&name, Some(&key_arn), &value),
                case,
            )
            .await;
        let read = emulator
            .sm_ok(
                "GetSecretValue",
                &json!({"SecretId": created["ARN"].as_str().unwrap_or_default()}),
                case,
            )
            .await;
        value.assert_round_trip(&read, case);
    }
}

#[tokio::test]
async fn an_update_naming_a_key_that_resolves_to_nothing_is_an_invalid_parameter() {
    // `UpdateSecretRequest$KmsKeyId` names a key the same way a create's does, so an
    // identifier that resolves to no key is the same fault of the value sent — and the
    // secret the update addressed is left exactly as it was.
    let stored = ValueCase::string("the stored value", "v1");
    let replacement = ValueCase::string("a replacement", "v2");
    for (index, key) in unresolvable_keys().iter().enumerate() {
        let emulator = Emulator::new();
        let case = format!("UpdateSecret naming {}", key.case);
        let name = format!("update-unresolvable-{index}");
        emulator
            .sm_ok("CreateSecret", &create_body(&name, None, &stored), &case)
            .await;
        let before = version_count(&emulator, &name, &case).await;

        let mut body = Map::new();
        body.insert("SecretId".to_string(), json!(&name));
        body.insert("KmsKeyId".to_string(), json!(&key.identifier));
        if let Value::Object(members) = replacement.wire_members() {
            body.extend(members);
        }
        let (code, message) = emulator
            .sm_err("UpdateSecret", &Value::Object(body), &case)
            .await;
        assert_eq!(
            code, "InvalidParameterException",
            "case {case:?}: expected InvalidParameterException, got {code} with {message:?}"
        );
        assert_relays_kms(
            &message,
            INVALID_KEY_SENTENCE,
            KEY_NOT_FOUND_CODE,
            &key.kms_phrase,
            &case,
        );

        let read = emulator
            .sm_ok("GetSecretValue", &json!({"SecretId": &name}), &case)
            .await;
        stored.assert_round_trip(&read, &case);
        assert_eq!(
            version_count(&emulator, &name, &case).await,
            before,
            "case {case:?}: a refused update stored a version"
        );
        let described = emulator
            .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &case)
            .await;
        assert_ne!(
            described["KmsKeyId"].as_str(),
            Some(key.identifier.as_str()),
            "case {case:?}: a refused update left the secret on the key it refused, got \
             {described}"
        );
    }
}

/// The key a request NAMES is resolved for its own sake, so a call that carries no
/// value — and therefore seals nothing — is refused for an identifier that names no
/// key just the same.
#[tokio::test]
async fn a_create_that_stores_no_value_still_resolves_the_key_it_names() {
    for (index, key) in unresolvable_keys().iter().enumerate() {
        let emulator = Emulator::new();
        let case = format!("a valueless CreateSecret naming {}", key.case);
        let name = format!("valueless-unresolvable-{index}");

        let (code, message) = emulator
            .sm_err(
                "CreateSecret",
                &json!({"Name": &name, "KmsKeyId": &key.identifier}),
                &case,
            )
            .await;
        assert_eq!(
            code, "InvalidParameterException",
            "case {case:?}: expected InvalidParameterException, got {code} with {message:?}"
        );
        assert_relays_kms(
            &message,
            INVALID_KEY_SENTENCE,
            KEY_NOT_FOUND_CODE,
            &key.kms_phrase,
            &case,
        );
        assert_no_secret(&emulator, &name, &case).await;

        // The refusal is about the identifier and nothing else: the same valueless
        // create under a key that EXISTS is stored, on that key and with no version.
        let prepared_case = format!("{case}, once a key exists");
        let (key_arn, _) = emulator.create_key(&prepared_case).await;
        emulator
            .sm_ok(
                "CreateSecret",
                &json!({"Name": &name, "KmsKeyId": &key_arn}),
                &prepared_case,
            )
            .await;
        let described = emulator
            .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &prepared_case)
            .await;
        assert_eq!(
            described["KmsKeyId"].as_str(),
            Some(key_arn.as_str()),
            "case {prepared_case:?}: expected the secret on the key it named, got {described}"
        );
        assert_eq!(
            version_count(&emulator, &name, &prepared_case).await,
            0,
            "case {prepared_case:?}: a create carrying no value stored a version"
        );
    }
}

/// The mirror for `UpdateSecret`: an update that stores no value still points the
/// secret at the key it names, so that key is resolved before anything changes — and
/// a refused one leaves the secret on the key it was already on, whichever key that
/// was, while an update naming no key at all is unaffected.
#[tokio::test]
async fn an_update_that_stores_no_value_still_resolves_the_key_it_names() {
    let stored = ValueCase::string("the stored value", "v1");
    // The two kinds of key a secret can already be on: the Amazon Web Services managed
    // key, which a create names by leaving `KmsKeyId` out, and a customer managed key.
    for (held_case, on_customer_key) in [
        ("a secret on the service-managed key", false),
        ("a secret on a customer managed key", true),
    ] {
        for (index, key) in unresolvable_keys().iter().enumerate() {
            let emulator = Emulator::new();
            let case = format!("{held_case}, a valueless UpdateSecret naming {}", key.case);
            let name = format!("valueless-update-unresolvable-{index}");
            let held_key = if on_customer_key {
                let (key_arn, _) = emulator.create_key(&case).await;
                Some(key_arn)
            } else {
                None
            };
            emulator
                .sm_ok(
                    "CreateSecret",
                    &create_body(&name, held_key.as_deref(), &stored),
                    &case,
                )
                .await;
            let before = version_count(&emulator, &name, &case).await;

            let (code, message) = emulator
                .sm_err(
                    "UpdateSecret",
                    &json!({"SecretId": &name, "KmsKeyId": &key.identifier}),
                    &case,
                )
                .await;
            assert_eq!(
                code, "InvalidParameterException",
                "case {case:?}: expected InvalidParameterException, got {code} with {message:?}"
            );
            assert_relays_kms(
                &message,
                INVALID_KEY_SENTENCE,
                KEY_NOT_FOUND_CODE,
                &key.kms_phrase,
                &case,
            );

            // Nothing about the secret moved: the key it was on, its versions and its
            // value are what they were.
            let described = emulator
                .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &case)
                .await;
            assert_eq!(
                described["KmsKeyId"].as_str(),
                held_key.as_deref(),
                "case {case:?}: expected the secret still on the key it was created \
                 under, got {described}"
            );
            assert_eq!(
                version_count(&emulator, &name, &case).await,
                before,
                "case {case:?}: a refused update changed the secret's versions"
            );
            let read = emulator
                .sm_ok("GetSecretValue", &json!({"SecretId": &name}), &case)
                .await;
            stored.assert_round_trip(&read, &case);

            // An update that names no key is not about a key at all, so it is served.
            let metadata_case = format!("{case}, then a metadata-only update");
            emulator
                .sm_ok(
                    "UpdateSecret",
                    &json!({"SecretId": &name, "Description": "still updatable"}),
                    &metadata_case,
                )
                .await;
            let described = emulator
                .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &metadata_case)
                .await;
            assert_eq!(
                described["Description"].as_str(),
                Some("still updatable"),
                "case {metadata_case:?}: expected the metadata update to be applied, got \
                 {described}"
            );
            assert_eq!(
                described["KmsKeyId"].as_str(),
                held_key.as_deref(),
                "case {metadata_case:?}: an update naming no key moved the secret's key, got \
                 {described}"
            );

            // And the same valueless update onto a key that EXISTS is applied.
            let prepared_case = format!("{case}, then a key that exists");
            let (key_arn, _) = emulator.create_key(&prepared_case).await;
            emulator
                .sm_ok(
                    "UpdateSecret",
                    &json!({"SecretId": &name, "KmsKeyId": &key_arn}),
                    &prepared_case,
                )
                .await;
            let described = emulator
                .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &prepared_case)
                .await;
            assert_eq!(
                described["KmsKeyId"].as_str(),
                Some(key_arn.as_str()),
                "case {prepared_case:?}: expected the secret on the key the update named, got \
                 {described}"
            );
            let read = emulator
                .sm_ok("GetSecretValue", &json!({"SecretId": &name}), &prepared_case)
                .await;
            stored.assert_round_trip(&read, &prepared_case);
        }
    }
}

// ---------------------------------------------------------------------------
// The class and the MESSAGE each kind of key failure is answered with, over the
// identifier forms and over both operations that name a key
// ---------------------------------------------------------------------------
//
// The rule the tables below assert: a request that NAMES the KMS key a secret is to be held
// under is refused FOR THAT KEY under the class AWS words that KIND of key failure with,
// carrying AWS's own message for it — the fixed sentence where AWS words the refusal itself,
// and the sentence KMS worded for the key where AWS reports what the KEY could not do — and
// nothing is created or changed. So a client branching on the error CODE tells a disabled
// key from a key of the wrong kind, and one matching the message reads the wording AWS
// sends.
//
// The rows span the KIND of key failure (four of them, two sharing one class with different
// sentences), the FORM the request names the key in, the member the value travels in, and
// the OPERATION that names the key — `CreateSecret`, which names the key a secret is created
// under, and `UpdateSecret`, which names the key a stored secret is moved onto, with and
// without a value of its own.

/// How AWS words the message of the class a kind of key failure is answered under.
#[derive(Debug, Clone, Copy)]
enum Worded {
    /// Fixed text, naming no key: AWS states the refusal itself, and what the caller named
    /// is in its own request.
    Fixed(&'static str),
    /// The sentence KMS worded for the key, which names it by its key ARN and then states
    /// what about it refused the call.
    StatesTheKey(&'static str),
}

impl Worded {
    /// The message this wording comes to for the key `key_arn`.
    fn message(self, key_arn: &str) -> String {
        match self {
            Self::Fixed(sentence) => sentence.to_string(),
            Self::StatesTheKey(phrase) => format!("{key_arn} {phrase}"),
        }
    }
}

/// One row of the key-failure table: how the key is minted, how it is brought into the state
/// under test, and the class and message a call naming it is refused with.
struct KindRow {
    case: &'static str,
    /// What `CreateKey` is given, which is what decides the KIND of key.
    created_as: Value,
    /// The KMS operation that brings the key into the state under test, with the members its
    /// own input requires beside `KeyId`; `None` for a kind that is the key's own type.
    prepared_by: Option<(&'static str, Value)>,
    code: &'static str,
    message: Worded,
}

/// The kinds of key failure a `KmsKeyId` can name, each made through KMS's own operations.
///
/// The sentences KMS words are its own, each for one refusal of `GenerateDataKey` — the
/// operation a write of a secret value performs on the secret's key: a key state is stated
/// as "&lt;key arn&gt; is &lt;that state, as prose&gt;."
/// (`smithy_query(query="shape",shape="KeyState",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`),
/// a key whose material is not a symmetric encryption key by "You must use a symmetric
/// encryption KMS key to encrypt data keys. You cannot use an asymmetric KMS key or a key in
/// a custom key store"
/// (`smithy_query(query="doc",shape="GenerateDataKey",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`),
/// and a key whose usage does not admit the operation by naming that usage and the operation
/// ("the KeyUsage value of the KMS key is incompatible with the API operation",
/// `smithy_query(query="doc",shape="InvalidKeyUsageException",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
fn kinds() -> Vec<KindRow> {
    vec![
        KindRow {
            case: "the key is disabled",
            created_as: json!({}),
            prepared_by: Some(("DisableKey", json!({}))),
            code: "InvalidParameterException",
            message: Worded::Fixed(DISABLED_KEY_SENTENCE),
        },
        KindRow {
            case: "the key is pending deletion",
            created_as: json!({}),
            prepared_by: Some(("ScheduleKeyDeletion", json!({"PendingWindowInDays": 7}))),
            code: "PreconditionNotMetException",
            message: Worded::StatesTheKey("is pending deletion."),
        },
        KindRow {
            case: "the key is an asymmetric encryption key",
            created_as: json!({"KeySpec": "RSA_2048", "KeyUsage": "ENCRYPT_DECRYPT"}),
            prepared_by: None,
            code: "InvalidRequestException",
            message: Worded::Fixed("You cannot generate a data key with an asymmetric CMK"),
        },
        KindRow {
            case: "the key's usage is signing and verification",
            created_as: json!({"KeySpec": "RSA_4096", "KeyUsage": "SIGN_VERIFY"}),
            prepared_by: None,
            code: "InvalidRequestException",
            message: Worded::StatesTheKey(
                "key usage is SIGN_VERIFY which is not valid for GenerateDataKey.",
            ),
        },
    ]
}

/// Which form the request names the key in: "the ARN, key ID, or alias of the KMS key"
/// (`CreateSecretRequest$KmsKeyId`, this service's Smithy model).
#[derive(Debug, Clone, Copy)]
enum KeyForm {
    KeyArn,
    KeyId,
    AliasName,
}

/// Every form, with the label each case reports itself under.
const KEY_FORMS: [(&str, KeyForm); 3] = [
    ("the key ARN", KeyForm::KeyArn),
    ("the bare key id", KeyForm::KeyId),
    ("an alias of the key", KeyForm::AliasName),
];

/// Mint the key `row` describes, point `alias` at it, bring it into the state under test and
/// answer the identifier `form` names it by, beside the key's own ARN.
async fn prepared_key(
    emulator: &Emulator,
    row: &KindRow,
    alias: &str,
    form: KeyForm,
    case: &str,
) -> (String, String) {
    let created = emulator.kms_ok("CreateKey", &row.created_as, case).await;
    let metadata = &created["KeyMetadata"];
    let key_arn = metadata["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reported no Arn in {created}"))
        .to_string();
    let key_id = metadata["KeyId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reported no KeyId in {created}"))
        .to_string();
    // The alias is pointed at the key BEFORE the key's state changes: an alias is created on
    // a key that is still usable, so the refusal under test is the key's and not the
    // alias's.
    emulator
        .kms_ok(
            "CreateAlias",
            &json!({"AliasName": alias, "TargetKeyId": &key_id}),
            case,
        )
        .await;
    if let Some((operation, extra)) = &row.prepared_by {
        let mut request = Map::new();
        request.insert("KeyId".to_string(), json!(&key_arn));
        if let Value::Object(members) = extra.clone() {
            request.extend(members);
        }
        emulator
            .kms_ok(operation, &Value::Object(request), case)
            .await;
    }
    let identifier = match form {
        KeyForm::KeyArn => key_arn.clone(),
        KeyForm::KeyId => key_id,
        KeyForm::AliasName => alias.to_string(),
    };
    (identifier, key_arn)
}

#[tokio::test]
async fn a_create_naming_a_key_that_cannot_encrypt_is_refused_by_its_kind_of_failure() {
    for (row_index, row) in kinds().iter().enumerate() {
        for (form_index, (form_label, form)) in KEY_FORMS.into_iter().enumerate() {
            for (value_index, value) in value_cases().iter().enumerate() {
                let case = format!("{}, named by {form_label}, {}", row.case, value.label);
                let emulator = Emulator::new();
                let alias = format!("alias/named-key-{row_index}-{form_index}-{value_index}");
                let (identifier, key_arn) = prepared_key(&emulator, row, &alias, form, &case).await;
                let name = format!("named-{row_index}-{form_index}-{value_index}");

                let (code, message) = emulator
                    .sm_err(
                        "CreateSecret",
                        &create_body(&name, Some(&identifier), value),
                        &case,
                    )
                    .await;
                assert_eq!(
                    code, row.code,
                    "case {case:?}: expected {}, got {code} with {message:?}",
                    row.code
                );
                let expected = row.message.message(&key_arn);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected AWS's message {expected:?}, got {message:?}"
                );
                assert_no_secret(&emulator, &name, &case).await;
            }
        }
    }
}

#[tokio::test]
async fn an_update_onto_a_key_that_cannot_encrypt_is_refused_and_the_old_key_is_kept() {
    // `UpdateSecretRequest$KmsKeyId` names the key a stored secret is moved onto the same
    // way a create's names the key it is created under, so the same kind of key failure is
    // the same refusal — and the secret keeps the key it was on, with its value still
    // readable under it.
    //
    // The rows per kind are the shapes such an update takes: one that only re-keys the
    // secret, and one that stores a value under the key it names.
    let stored = ValueCase::string("the stored value", "v1");
    for (row_index, row) in kinds().iter().enumerate() {
        for (shape_index, replacement) in [
            None,
            Some(ValueCase::string("a replacement", "v2")),
            Some(ValueCase::binary("a replacement blob", vec![0x01, 0x02])),
        ]
        .into_iter()
        .enumerate()
        {
            let shape = match &replacement {
                Some(value) => format!("storing {}", value.label),
                None => "re-keying only".to_string(),
            };
            let case = format!("{}, {shape}", row.case);
            let emulator = Emulator::new();
            let name = format!("rekey-{row_index}-{shape_index}");
            // The secret starts on a key nothing is wrong with, so the refusal below is the
            // NEW key's and the old key is one that still works.
            let (old_key, _) = emulator.create_key(&case).await;
            emulator
                .sm_ok(
                    "CreateSecret",
                    &create_body(&name, Some(&old_key), &stored),
                    &case,
                )
                .await;
            let versions_before = version_count(&emulator, &name, &case).await;

            let alias = format!("alias/rekey-{row_index}-{shape_index}");
            let (identifier, key_arn) =
                prepared_key(&emulator, row, &alias, KeyForm::KeyArn, &case).await;
            let mut body = Map::new();
            body.insert("SecretId".to_string(), json!(&name));
            body.insert("KmsKeyId".to_string(), json!(&identifier));
            if let Some(value) = &replacement {
                if let Value::Object(members) = value.wire_members() {
                    body.extend(members);
                }
            }
            let (code, message) = emulator
                .sm_err("UpdateSecret", &Value::Object(body), &case)
                .await;
            assert_eq!(
                code, row.code,
                "case {case:?}: expected {}, got {code} with {message:?}",
                row.code
            );
            let expected = row.message.message(&key_arn);
            assert_eq!(
                message, expected,
                "case {case:?}: expected AWS's message {expected:?}, got {message:?}"
            );

            // The secret is exactly as it was: on the key it was created under, with the
            // versions it held, and its value still readable through that key.
            let described = emulator
                .sm_ok("DescribeSecret", &json!({"SecretId": &name}), &case)
                .await;
            assert_eq!(
                described["KmsKeyId"].as_str(),
                Some(old_key.as_str()),
                "case {case:?}: expected the secret to keep the key it was on, got {described}"
            );
            assert_eq!(
                version_count(&emulator, &name, &case).await,
                versions_before,
                "case {case:?}: a refused update stored a version"
            );
            let read = emulator
                .sm_ok("GetSecretValue", &json!({"SecretId": &name}), &case)
                .await;
            stored.assert_round_trip(&read, &case);
        }
    }
}

#[tokio::test]
async fn the_identical_call_is_served_once_the_key_can_encrypt() {
    // The kind of key failure a caller can put right is the key's STATE, so these are the
    // rows: the identical create and the identical re-key are served once the key is brought
    // back into a state that encrypts, which is what shows the refusals above are the key's
    // state and nothing else about the request.
    let value = ValueCase::string("a string value", "v1");
    for (index, (case, prepared, restore)) in [
        (
            "a disabled key that is enabled again",
            ("DisableKey", json!({})),
            vec![("EnableKey", json!({}))],
        ),
        (
            "a key whose scheduled deletion is cancelled",
            ("ScheduleKeyDeletion", json!({"PendingWindowInDays": 7})),
            vec![("CancelKeyDeletion", json!({})), ("EnableKey", json!({}))],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let emulator = Emulator::new();
        let (key_arn, _) = emulator.create_key(case).await;
        let name = format!("restored-{index}");
        let mut request = Map::new();
        request.insert("KeyId".to_string(), json!(&key_arn));
        if let Value::Object(members) = prepared.1 {
            request.extend(members);
        }
        emulator
            .kms_ok(prepared.0, &Value::Object(request), case)
            .await;
        let (code, _) = emulator
            .sm_err(
                "CreateSecret",
                &create_body(&name, Some(&key_arn), &value),
                case,
            )
            .await;
        assert_ne!(
            code, "ResourceExistsException",
            "case {case:?}: the create must be refused for the key, not for the name"
        );
        assert_no_secret(&emulator, &name, case).await;

        for (operation, extra) in restore {
            let mut request = Map::new();
            request.insert("KeyId".to_string(), json!(&key_arn));
            if let Value::Object(members) = extra {
                request.extend(members);
            }
            emulator
                .kms_ok(operation, &Value::Object(request), case)
                .await;
        }

        // The same create, now stored and readable under that key.
        let created = emulator
            .sm_ok(
                "CreateSecret",
                &create_body(&name, Some(&key_arn), &value),
                case,
            )
            .await;
        let read = emulator
            .sm_ok(
                "GetSecretValue",
                &json!({"SecretId": created["ARN"].as_str().unwrap_or_default()}),
                case,
            )
            .await;
        value.assert_round_trip(&read, case);

        // And the same key is one another secret can be moved ONTO, which is the update
        // half of the same rule.
        let moved = format!("moved-{index}");
        emulator
            .sm_ok("CreateSecret", &create_body(&moved, None, &value), case)
            .await;
        emulator
            .sm_ok(
                "UpdateSecret",
                &json!({"SecretId": &moved, "KmsKeyId": &key_arn}),
                case,
            )
            .await;
        let described = emulator
            .sm_ok("DescribeSecret", &json!({"SecretId": &moved}), case)
            .await;
        assert_eq!(
            described["KmsKeyId"].as_str(),
            Some(key_arn.as_str()),
            "case {case:?}: expected the secret to be moved onto the key, got {described}"
        );
        let read = emulator
            .sm_ok("GetSecretValue", &json!({"SecretId": &moved}), case)
            .await;
        value.assert_round_trip(&read, case);
    }
}
