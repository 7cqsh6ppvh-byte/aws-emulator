// SPDX-License-Identifier: CC0-1.0

//! Every family of card data this service generates and verifies, end to end over the
//! wire.
//!
//! `GenerateCardValidationData` takes a `CardGenerationAttributes` union and
//! `VerifyCardValidationData` a `CardVerificationAttributes` one, and every member of
//! each names card data the operation computes: the card verification values, the
//! American Express security codes, the dynamic card verification values and codes, and
//! the cardholder verification value. Two rules are under test here, each over a table
//! that spans those catalogs rather than the one member a recording happened to carry:
//!
//! 1. Every member of the generation union answers a `ValidationData` of the requested
//!    length that the verifying half then accepts under the same key and the same
//!    attributes, and the value is computed from the card data that member carries — a
//!    request differing in any one of its fields gets a different value.
//! 2. `ValidationDataLength` is the modelled `IntegerRangeBetween3And5Type`, so a request
//!    naming a length outside 3..5 is the modelled `ValidationException` carrying the
//!    constraint clause and a `fieldList` entry for that member, and the lengths inside
//!    it are each served.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::{
    create_key, data, emulator, error_code, error_message, generate_verify, ok_data, string, Key,
    USAGE_CARD_VERIFICATION,
};

/// `POST /cardvalidationdata/generate` and `POST /cardvalidationdata/verify`.
const GENERATE_URI: &str = "/cardvalidationdata/generate";
const VERIFY_URI: &str = "/cardvalidationdata/verify";

/// The account number these cases work with, within `PrimaryAccountNumberType`
/// (12..19 digits).
const CARD: &str = "349876543210987";

/// Every member of the modelled `CardGenerationAttributes` union, with the attributes it
/// carries. Source: `smithy_query(query="shape",shape="CardGenerationAttributes")` and
/// the member shapes it targets — `CardExpiryDateType` (4 digits), `ServiceCodeType`
/// (3 digits), `NumberLengthEquals2`, `HexLengthBetween2And8`, `HexLengthBetween2And4`
/// and `TrackDataType` (2..160 hexadecimal characters).
fn generation_families() -> Vec<(&'static str, Value)> {
    vec![
        (
            "CardVerificationValue1",
            json!({"CardExpiryDate": "0930", "ServiceCode": "201"}),
        ),
        ("CardVerificationValue2", json!({"CardExpiryDate": "0930"})),
        (
            "AmexCardSecurityCodeVersion1",
            json!({"CardExpiryDate": "0930"}),
        ),
        (
            "AmexCardSecurityCodeVersion2",
            json!({"CardExpiryDate": "0930", "ServiceCode": "201"}),
        ),
        (
            "CardHolderVerificationValue",
            json!({
                "UnpredictableNumber": "1A2B3C4D",
                "PanSequenceNumber": "01",
                "ApplicationTransactionCounter": "0008",
            }),
        ),
        (
            "DynamicCardVerificationCode",
            json!({
                "UnpredictableNumber": "1A2B3C4D",
                "PanSequenceNumber": "01",
                "ApplicationTransactionCounter": "0008",
                "TrackData": "4111111111111111309220110000",
            }),
        ),
        (
            "DynamicCardVerificationValue",
            json!({
                "PanSequenceNumber": "01",
                "CardExpiryDate": "0930",
                "ServiceCode": "201",
                "ApplicationTransactionCounter": "0008",
            }),
        ),
    ]
}

/// One member of a card data union, as a request carries it.
fn attributes(member: &str, members: &Value) -> Value {
    json!({member: members.clone()})
}

/// The `GenerateCardValidationData` body, with `ValidationDataLength` only when the case
/// names one — a request that names none takes the member's documented default.
fn generate_body(key_arn: &str, pan: &str, attributes: &Value, length: Option<i64>) -> Value {
    let mut body = json!({
        "KeyIdentifier": key_arn,
        "PrimaryAccountNumber": pan,
        "GenerationAttributes": attributes.clone(),
    });
    if let (Some(length), Value::Object(target)) = (length, &mut body) {
        target.insert("ValidationDataLength".to_string(), json!(length));
    }
    body
}

/// The `VerifyCardValidationData` body.
fn verify_body(key_arn: &str, pan: &str, attributes: &Value, validation_data: &str) -> Value {
    json!({
        "KeyIdentifier": key_arn,
        "PrimaryAccountNumber": pan,
        "VerificationAttributes": attributes.clone(),
        "ValidationData": validation_data,
    })
}

/// A card verification key that generates and verifies, which is the key both halves of
/// the pair run under.
async fn card_verification_key(router: &MultiServiceRouter, key_algorithm: &str) -> Key {
    create_key(
        router,
        key_algorithm,
        USAGE_CARD_VERIFICATION,
        generate_verify(),
    )
    .await
}

#[tokio::test]
async fn every_card_generation_family_answers_a_value_its_verify_accepts() {
    let router = emulator();
    // The table spans the whole modelled `CardGenerationAttributes` catalog, so a member
    // the model gains later fails this assertion rather than going untested.
    let covered: BTreeSet<&str> = generation_families()
        .into_iter()
        .map(|(member, _)| member)
        .collect();
    assert_eq!(
        covered,
        BTreeSet::from([
            "AmexCardSecurityCodeVersion1",
            "AmexCardSecurityCodeVersion2",
            "CardHolderVerificationValue",
            "CardVerificationValue1",
            "CardVerificationValue2",
            "DynamicCardVerificationCode",
            "DynamicCardVerificationValue",
        ]),
        "the table must span every modelled CardGenerationAttributes member"
    );

    // Each Triple DES card verification key algorithm, every family, the default length
    // and each length the modelled range admits.
    for key_algorithm in ["TDES_2KEY", "TDES_3KEY"] {
        let key = card_verification_key(&router, key_algorithm).await;
        for (member, members) in generation_families() {
            let set = attributes(member, &members);
            for length in [None, Some(3), Some(4), Some(5)] {
                let case = format!("{key_algorithm}/{member}/{length:?}");
                let generated = ok_data(
                    &router,
                    GENERATE_URI,
                    &generate_body(&key.arn, CARD, &set, length),
                )
                .await;
                let validation_data = string(&generated, "ValidationData").to_string();
                // "The length of the CVV or CSC to be generated. The default value is 3"
                // (`GenerateCardValidationData$ValidationDataLength`).
                let expected = length.unwrap_or(3);
                assert_eq!(
                    i64::try_from(validation_data.chars().count()).unwrap_or_default(),
                    expected,
                    "case {case}: expected {expected} digits, got {validation_data:?}"
                );
                assert!(
                    validation_data.chars().all(|digit| digit.is_ascii_digit()),
                    "case {case}: expected decimal digits, got {validation_data:?}"
                );
                assert_eq!(
                    (string(&generated, "KeyArn"), string(&generated, "KeyCheckValue")),
                    (key.arn.as_str(), key.key_check_value.as_str()),
                    "case {case}: expected the key's own ARN and check value, got {generated}"
                );

                let verified = ok_data(
                    &router,
                    VERIFY_URI,
                    &verify_body(&key.arn, CARD, &set, &validation_data),
                )
                .await;
                assert_eq!(
                    string(&verified, "KeyCheckValue"),
                    key.key_check_value,
                    "case {case}: verify must carry the key's own check value, got {verified}"
                );

                // The same request answers the same value: the value is computed from the
                // card data and the key, and nothing else.
                let again = ok_data(
                    &router,
                    GENERATE_URI,
                    &generate_body(&key.arn, CARD, &set, length),
                )
                .await;
                assert_eq!(
                    string(&again, "ValidationData"),
                    validation_data,
                    "case {case}: the same request must answer the same value, got {again}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_card_data_value_is_computed_from_every_field_its_family_carries() {
    let router = emulator();
    let key = card_verification_key(&router, "TDES_2KEY").await;
    // One row per field of each family, each changing exactly that field: the value a
    // family computes has to follow every field it carries, and the account number.
    for (member, members) in generation_families() {
        let set = attributes(member, &members);
        let reference = generated_value(&router, &key.arn, CARD, &set).await;
        // Every member of this family, changed one at a time, plus the account number the
        // whole family is computed for.
        let fields: Vec<String> = members
            .as_object()
            .unwrap_or_else(|| panic!("case {member}: the attributes are an object"))
            .keys()
            .cloned()
            .collect();
        for field in fields {
            let mut changed = members.clone();
            let current = string(&members, &field).to_string();
            if let Value::Object(target) = &mut changed {
                target.insert(field.clone(), json!(stepped_hex(&current)));
            }
            let other =
                generated_value(&router, &key.arn, CARD, &attributes(member, &changed)).await;
            assert_ne!(
                other, reference,
                "case {member}/{field}: changing {field} from {current:?} to \
                 {:?} must change the value, both gave {reference:?}",
                stepped_hex(&current)
            );
        }
        let other_card = generated_value(&router, &key.arn, "411111111111111", &set).await;
        assert_ne!(
            other_card, reference,
            "case {member}/PrimaryAccountNumber: another card must compute another value, \
             both gave {reference:?}"
        );
    }
}

/// The five-digit value this key computes for `pan` and `attributes`, read back through
/// `GenerateCardValidationData`. Five digits is the longest value the modelled
/// `ValidationDataLength` range admits, which is where two different inputs are least
/// likely to compute the same value.
async fn generated_value(
    router: &MultiServiceRouter,
    key_arn: &str,
    pan: &str,
    attributes: &Value,
) -> String {
    let generated = ok_data(
        router,
        GENERATE_URI,
        &generate_body(key_arn, pan, attributes, Some(5)),
    )
    .await;
    string(&generated, "ValidationData").to_string()
}

/// `value` with its leading character stepped on by one within its own alphabet: a value
/// of the same length and the same member's pattern that is certainly not the one it was
/// made from. A decimal member stays decimal, so a stepped `ServiceCode` or expiry date
/// still satisfies `^[0-9]+$`.
fn stepped_hex(value: &str) -> String {
    let mut characters: Vec<char> = value.chars().collect();
    let first = characters.first().copied().unwrap_or('0');
    let stepped = first
        .to_digit(10)
        .map(|digit| char::from_digit((digit + 1) % 10, 10).unwrap_or('0'))
        .unwrap_or('1');
    if !characters.is_empty() {
        characters[0] = stepped;
    }
    characters.into_iter().collect()
}

#[tokio::test]
async fn the_discover_dynamic_code_is_verified_rather_than_refused() {
    let router = emulator();
    let key = card_verification_key(&router, "TDES_2KEY").await;
    // `DiscoverDynamicCardVerificationCode` is the one member only the VERIFYING union
    // carries (`smithy_query(query="shape",shape="CardVerificationAttributes")`), so it
    // has no generated value to present: a value that is not the one the key computes is
    // a failed verification, which is the operation answering rather than refusing the
    // member.
    let set = attributes(
        "DiscoverDynamicCardVerificationCode",
        &json!({
            "CardExpiryDate": "0930",
            "UnpredictableNumber": "1A2B3C4D",
            "ApplicationTransactionCounter": "0008",
        }),
    );
    let mut failures = 0;
    for presented in ["00000", "11111", "22222"] {
        let (status, parsed) = data(
            &router,
            VERIFY_URI,
            &verify_body(&key.arn, CARD, &set, presented),
        )
        .await;
        if status == 200 {
            // The key computes exactly this value for this transaction, which verifies.
            continue;
        }
        failures += 1;
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "VerificationFailedException"),
            "case {presented}: expected a verification result, got {status} {parsed}"
        );
        assert_eq!(
            string(&parsed, "Reason"),
            "INVALID_VALIDATION_DATA",
            "case {presented}: the refusal must name the reason, got {parsed}"
        );
    }
    assert!(
        failures > 0,
        "at least one of the presented values must not be the one the key computes"
    );
}

#[tokio::test]
async fn a_validation_data_length_outside_the_modelled_range_is_a_validation_error() {
    let router = emulator();
    let key = card_verification_key(&router, "TDES_2KEY").await;
    let set = attributes(
        "AmexCardSecurityCodeVersion2",
        &json!({"CardExpiryDate": "0930", "ServiceCode": "201"}),
    );
    // The modelled `IntegerRangeBetween3And5Type` (@range 3..5): each published bound and
    // the length between them are served, and one past each bound is refused.
    for length in [3, 4, 5] {
        let generated = ok_data(
            &router,
            GENERATE_URI,
            &generate_body(&key.arn, CARD, &set, Some(length)),
        )
        .await;
        assert_eq!(
            i64::try_from(string(&generated, "ValidationData").chars().count())
                .unwrap_or_default(),
            length,
            "case length {length}: expected a value of that length, got {generated}"
        );
    }
    let clause = "Value at '/ValidationDataLength' failed to satisfy constraint: Member must \
                  be between 3 and 5, inclusive";
    for length in [2, 6] {
        let (status, parsed) = data(
            &router,
            GENERATE_URI,
            &generate_body(&key.arn, CARD, &set, Some(length)),
        )
        .await;
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "ValidationException"),
            "case length {length}: expected a 400 ValidationException, got {status} {parsed}"
        );
        assert_eq!(
            error_message(&parsed),
            format!("1 validation error detected. {clause}"),
            "case length {length}: expected the constraint envelope, got {parsed}"
        );
        let field_list = parsed
            .get("fieldList")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case length {length}: expected a fieldList in {parsed}"));
        let entries: Vec<(&str, &str)> = field_list
            .iter()
            .map(|entry| {
                (
                    entry.get("path").and_then(Value::as_str).unwrap_or_default(),
                    entry
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            entries,
            vec![("/ValidationDataLength", clause)],
            "case length {length}: expected one fieldList entry for the member, got {parsed}"
        );
    }
}
