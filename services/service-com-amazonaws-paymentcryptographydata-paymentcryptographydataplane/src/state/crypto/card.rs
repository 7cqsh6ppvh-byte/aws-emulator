// SPDX-License-Identifier: CC0-1.0

//! The card data values `GenerateCardValidationData` computes and
//! `VerifyCardValidationData` checks, one reading of the modelled attribute unions for
//! both halves of that pair.
//!
//! Every member of `CardGenerationAttributes` and of `CardVerificationAttributes` names
//! card data of one of two kinds, and each kind is one published computation run over the
//! card verification key's own working material:
//!
//! * a code PRINTED on the card — the card verification values and the American Express
//!   security codes — is the published CVV/CSC computation
//!   ([`super::card_validation_data`]): the account number, the expiry date and the
//!   service code in the two-block card data block, encrypted, and the result
//!   decimalised. Which of those fields an attribute set carries is what distinguishes
//!   its member: `CardVerificationValue1` and `AmexCardSecurityCodeVersion2` carry an
//!   expiry date and a service code, `CardVerificationValue2` an expiry date alone (the
//!   CVV2 service code stands in for the one it does not carry), and
//!   `AmexCardSecurityCodeVersion1` an expiry date with no service code at all.
//! * a value the card computes PER TRANSACTION — the dynamic card verification values and
//!   codes, and the cardholder verification value — is the retail MAC of ISO 9797-1
//!   algorithm 3, the chain [`super::generate_mac`] already computes for the modelled
//!   `MacAlgorithm` of that name, over the account number and that attribute set's own
//!   transaction fields, decimalised the same way. A transaction value is a MAC of the
//!   transaction's data rather than of a fixed-width card data block, because the fields
//!   those members carry (track data up to 160 hexadecimal characters, an unpredictable
//!   number, a transaction counter) do not fit one.
//!
//! Both kinds are computed, never drawn: the same request under the same key answers the
//! same value, which is what lets `VerifyCardValidationData` recompute what
//! `GenerateCardValidationData` answered and compare the two, and no value is stored
//! anywhere.

use super::{decimalised, CVV2_SERVICE_CODE};
use crate::ops::types::{CardGenerationAttributes, CardVerificationAttributes};

/// What one attribute set's value is computed over, and by which of the two
/// computations.
#[derive(Debug)]
enum CardData<'a> {
    /// A code printed on the card: the expiry date and the service code that go into the
    /// card data block beside the account number. An attribute set carrying no service
    /// code contributes none, and the block carries the account number and the expiry
    /// date alone.
    Printed {
        expiry_date: &'a str,
        service_code: &'a str,
    },
    /// A value the card computes per transaction: the transaction's own fields, in the
    /// order the attribute set's own shape lists them.
    Transaction(Vec<&'a str>),
}

/// The card data value `attributes` names for `pan` under the card verification key
/// `key_algorithm` and `material` name, `length` digits long, or the reason it could not
/// be computed.
pub fn generated(
    key_algorithm: &str,
    material: &[u8],
    pan: &str,
    attributes: &CardGenerationAttributes,
    length: usize,
) -> Result<String, String> {
    value(key_algorithm, material, pan, &generation(attributes), length)
}

/// The card data value `attributes` names for `pan`, for the verifying half of the pair
/// to compare what it was presented against.
///
/// The same reading as [`generated`] over the verification union, which carries the same
/// members plus the Discover dynamic code: what the verifying half recomputes is what the
/// generating half computed, so a value this service generated verifies under the same
/// key and the same attributes.
pub fn verified(
    key_algorithm: &str,
    material: &[u8],
    pan: &str,
    attributes: &CardVerificationAttributes,
    length: usize,
) -> Result<String, String> {
    value(
        key_algorithm,
        material,
        pan,
        &verification(attributes),
        length,
    )
}

/// What each member of the modelled `CardGenerationAttributes` union is computed over
/// (`smithy_query(query="shape",shape="CardGenerationAttributes")`).
fn generation(attributes: &CardGenerationAttributes) -> CardData<'_> {
    match attributes {
        CardGenerationAttributes::CardVerificationValue1(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: &set.service_code,
        },
        CardGenerationAttributes::CardVerificationValue2(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: CVV2_SERVICE_CODE,
        },
        CardGenerationAttributes::AmexCardSecurityCodeVersion1(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: NO_SERVICE_CODE,
        },
        CardGenerationAttributes::AmexCardSecurityCodeVersion2(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: &set.service_code,
        },
        CardGenerationAttributes::CardHolderVerificationValue(set) => CardData::Transaction(vec![
            &set.unpredictable_number,
            &set.pan_sequence_number,
            &set.application_transaction_counter,
        ]),
        CardGenerationAttributes::DynamicCardVerificationCode(set) => CardData::Transaction(vec![
            &set.unpredictable_number,
            &set.pan_sequence_number,
            &set.application_transaction_counter,
            &set.track_data,
        ]),
        CardGenerationAttributes::DynamicCardVerificationValue(set) => CardData::Transaction(vec![
            &set.pan_sequence_number,
            &set.card_expiry_date,
            &set.service_code,
            &set.application_transaction_counter,
        ]),
    }
}

/// What each member of the modelled `CardVerificationAttributes` union is computed over
/// (`smithy_query(query="shape",shape="CardVerificationAttributes")`): the generation
/// members read exactly as [`generation`] reads them, and the one member only the
/// verifying half carries.
fn verification(attributes: &CardVerificationAttributes) -> CardData<'_> {
    match attributes {
        CardVerificationAttributes::CardVerificationValue1(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: &set.service_code,
        },
        CardVerificationAttributes::CardVerificationValue2(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: CVV2_SERVICE_CODE,
        },
        CardVerificationAttributes::AmexCardSecurityCodeVersion1(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: NO_SERVICE_CODE,
        },
        CardVerificationAttributes::AmexCardSecurityCodeVersion2(set) => CardData::Printed {
            expiry_date: &set.card_expiry_date,
            service_code: &set.service_code,
        },
        CardVerificationAttributes::CardHolderVerificationValue(set) => {
            CardData::Transaction(vec![
                &set.unpredictable_number,
                &set.pan_sequence_number,
                &set.application_transaction_counter,
            ])
        }
        CardVerificationAttributes::DynamicCardVerificationCode(set) => CardData::Transaction(vec![
            &set.unpredictable_number,
            &set.pan_sequence_number,
            &set.application_transaction_counter,
            &set.track_data,
        ]),
        CardVerificationAttributes::DynamicCardVerificationValue(set) => {
            CardData::Transaction(vec![
                &set.pan_sequence_number,
                &set.card_expiry_date,
                &set.service_code,
                &set.application_transaction_counter,
            ])
        }
        CardVerificationAttributes::DiscoverDynamicCardVerificationCode(set) => {
            CardData::Transaction(vec![
                &set.card_expiry_date,
                &set.unpredictable_number,
                &set.application_transaction_counter,
            ])
        }
    }
}

/// The service code of an attribute set that carries none: the card data block then
/// carries the account number and the expiry date and nothing else.
const NO_SERVICE_CODE: &str = "";

/// The value `data` computes to under the key, by the computation its own kind names.
fn value(
    key_algorithm: &str,
    material: &[u8],
    pan: &str,
    data: &CardData<'_>,
    length: usize,
) -> Result<String, String> {
    match data {
        CardData::Printed {
            expiry_date,
            service_code,
        } => super::card_validation_data(
            key_algorithm,
            material,
            pan,
            expiry_date,
            service_code,
            length,
        ),
        CardData::Transaction(fields) => transaction(key_algorithm, material, pan, fields, length),
    }
}

/// The per-transaction value of `pan` and `fields` under `material`, `length` digits
/// long.
///
/// The retail MAC of ISO 9797-1 algorithm 3 — the chain the parent module already
/// computes for the modelled `MacAlgorithm` of that name — over the account number
/// followed by the attribute set's fields, with the MAC's hexadecimal characters then
/// decimalised as the published card data decimalisation does it.
fn transaction(
    key_algorithm: &str,
    material: &[u8],
    pan: &str,
    fields: &[&str],
    length: usize,
) -> Result<String, String> {
    // The same key this family's printed-code computation requires: a double-length Triple
    // DES card verification key, since the chain below runs that cipher's halves. Asked
    // here, and worded as the card data computation words it, so a key of another algorithm
    // is told which key the operation needs rather than which MAC algorithm it named.
    if !matches!(key_algorithm, "TDES_2KEY" | "TDES_3KEY") {
        return Err(super::card_key_unusable(key_algorithm));
    }
    let mut digits = pan.to_string();
    for field in fields {
        digits.push_str(field);
    }
    // The MAC runs over BYTES, and a field set can carry an odd number of hexadecimal
    // characters (an account number of fifteen digits, say), so a trailing half byte takes
    // a zero nibble — which is the data's own last nibble followed by nothing.
    if !digits.len().is_multiple_of(super::HEX_CHARACTERS_PER_BYTE) {
        digits.push('0');
    }
    // Every field decoded here is `@pattern ^[0-9a-fA-F]+$` or `^[0-9]+$`, so the boundary
    // has already refused a value that is not hexadecimal: a value that still does not
    // decode is this emulator's own invariant rather than the caller's request, and it is
    // stated as a value this key computes none of rather than guessed at.
    let data = hex::decode(&digits).map_err(|_| super::CARD_DATA_UNCOMPUTABLE.to_string())?;
    let mac = super::generate_mac(RETAIL_MAC_ALGORITHM, key_algorithm, material, &data)
        .map_err(|refusal| match refusal {
            super::MacRefusal::Invalid(message) | super::MacRefusal::Unusable(message) => message,
            super::MacRefusal::NotImplemented(_) => super::CARD_DATA_UNCOMPUTABLE.to_string(),
        })?;
    let value = decimalised(&hex::encode_upper(mac), length);
    if value.len() < length {
        return Err(super::CARD_DATA_UNCOMPUTABLE.to_string());
    }
    Ok(value)
}

/// The modelled `MacAlgorithm` name of the chain a per-transaction value is computed with:
/// the retail MAC, which [`super::generate_mac`] computes for every operation of this
/// service that asks for it.
const RETAIL_MAC_ALGORITHM: &str = "ISO9797_ALGORITHM3";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        AmexCardSecurityCodeVersion1, AmexCardSecurityCodeVersion2, CardVerificationValue1,
        DynamicCardVerificationValue,
    };

    /// Fixture material of a double-length Triple DES key: the bytes a computation runs
    /// under here, which are a key's own in the running service.
    fn material() -> Vec<u8> {
        (0u8..16).map(|byte| byte.wrapping_mul(7).wrapping_add(3)).collect()
    }

    #[test]
    fn every_generation_attribute_set_answers_the_requested_number_of_digits() {
        let material = material();
        let sets: Vec<(&str, CardGenerationAttributes)> = vec![
            (
                "CardVerificationValue1",
                CardGenerationAttributes::CardVerificationValue1(CardVerificationValue1 {
                    card_expiry_date: "0930".to_string(),
                    service_code: "201".to_string(),
                }),
            ),
            (
                "AmexCardSecurityCodeVersion1",
                CardGenerationAttributes::AmexCardSecurityCodeVersion1(
                    AmexCardSecurityCodeVersion1 {
                        card_expiry_date: "0930".to_string(),
                    },
                ),
            ),
            (
                "AmexCardSecurityCodeVersion2",
                CardGenerationAttributes::AmexCardSecurityCodeVersion2(
                    AmexCardSecurityCodeVersion2 {
                        card_expiry_date: "0930".to_string(),
                        service_code: "201".to_string(),
                    },
                ),
            ),
            (
                "DynamicCardVerificationValue",
                CardGenerationAttributes::DynamicCardVerificationValue(
                    DynamicCardVerificationValue {
                        pan_sequence_number: "01".to_string(),
                        card_expiry_date: "0930".to_string(),
                        service_code: "201".to_string(),
                        application_transaction_counter: "0008".to_string(),
                    },
                ),
            ),
        ];
        for length in 3..=5 {
            for (name, attributes) in &sets {
                let value = generated("TDES_2KEY", &material, "349876543210987", attributes, length)
                    .unwrap_or_else(|refusal| {
                        panic!("case {name}/{length}: expected a value, got {refusal}")
                    });
                assert_eq!(
                    value.chars().count(),
                    length,
                    "case {name}/{length}: expected {length} digits, got {value:?}"
                );
                assert!(
                    value.chars().all(|digit| digit.is_ascii_digit()),
                    "case {name}/{length}: expected decimal digits, got {value:?}"
                );
            }
        }
    }

    #[test]
    fn a_transaction_value_changes_with_every_field_it_is_computed_over() {
        let material = material();
        let base = DynamicCardVerificationValue {
            pan_sequence_number: "01".to_string(),
            card_expiry_date: "0930".to_string(),
            service_code: "201".to_string(),
            application_transaction_counter: "0008".to_string(),
        };
        let value = |set: &DynamicCardVerificationValue, pan: &str| {
            generated(
                "TDES_2KEY",
                &material,
                pan,
                &CardGenerationAttributes::DynamicCardVerificationValue(set.clone()),
                5,
            )
            .expect("the dynamic value computes")
        };
        let reference = value(&base, "4111111111111111");
        let mut counter = base.clone();
        counter.application_transaction_counter = "0009".to_string();
        let mut sequence = base.clone();
        sequence.pan_sequence_number = "02".to_string();
        for (case, other) in [
            ("ApplicationTransactionCounter", value(&counter, "4111111111111111")),
            ("PanSequenceNumber", value(&sequence, "4111111111111111")),
            ("PrimaryAccountNumber", value(&base, "4111111111111129")),
        ] {
            assert_ne!(
                reference, other,
                "case {case}: a different {case} must give a different value, both gave \
                 {reference:?}"
            );
        }
        assert_eq!(
            reference,
            value(&base, "4111111111111111"),
            "case repeat: the same request must give the same value, got {reference:?}"
        );
    }
}
