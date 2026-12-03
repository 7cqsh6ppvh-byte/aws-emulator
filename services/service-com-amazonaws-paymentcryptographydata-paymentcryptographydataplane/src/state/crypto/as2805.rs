// SPDX-License-Identifier: CC0-1.0

//! The AS2805 node-to-node KEK validation: the random keys two payment processing
//! nodes exchange to prove that each holds the key encrypting key the other does.
//!
//! Two nodes that are about to exchange session keys first check that the sending KEK
//! (KEKs) of one really is the receiving KEK (KEKr) of the other. The check is a
//! challenge the KEK itself answers:
//!
//! 1. the initiating node draws a RANDOM KEY (KR) of the length the key it is about to
//!    establish takes, and sends it encrypted under its sending KEK — that ciphertext
//!    is the random key send (KRs);
//! 2. the partner node decrypts KRs under its receiving KEK, which recovers KR only if
//!    the two nodes really hold the same key, INVERTS it, and sends that back encrypted
//!    under the same KEK — the random key receive (KRr);
//! 3. the initiating node compares the KRr it is handed with the KRr it computed for
//!    itself when it generated the request. They agree exactly when the two KEKs match.
//!
//! So one computation serves both halves of the exchange — the random key is encrypted,
//! and so is its inverse — and which half the caller asks for decides only where the
//! random key comes from: drawn here for a validation REQUEST, recovered from the
//! incoming KRs for a validation RESPONSE. That is what makes the answer checkable:
//! the response to the KRs of a request computes the very same KRr the request
//! answered with, because decrypting the one recovers the random key the other drew.
//!
//! The key the random key is encrypted under is a VARIANT of the KEK rather than the
//! KEK itself — the AS2805 variant construction, a mask XORed into the leading bytes of
//! every eight-byte component of the key, which is what the request's
//! `RandomKeySendVariantMask` selects. Nothing here is stored: both halves are a
//! function of the KEK's own working material, the variant mask and the random key
//! alone.

use ::rand::RngCore;

use super::{each_block, material_len, BlockCipher, HEX_CHARACTERS_PER_BYTE};

/// The `RandomKeySendVariantMask` value naming the one-byte variant.
const VARIANT_MASK_82: &str = "VARIANT_MASK_82";

/// The `RandomKeySendVariantMask` value naming the two-byte variant.
const VARIANT_MASK_82C0: &str = "VARIANT_MASK_82C0";

/// The bytes `VARIANT_MASK_82` XORs into each component of the key.
const VARIANT_82: [u8; 1] = [0x82];

/// The bytes `VARIANT_MASK_82C0` XORs into each component of the key.
const VARIANT_82C0: [u8; 2] = [0x82, 0xC0];

/// The component a variant mask is applied over: the eight-byte key component AS2805
/// defines its variants on, which is also the length every random key this exchange
/// carries is a whole number of.
const KEY_COMPONENT_BYTES: usize = 8;

/// The shortest random key the modelled `As2805RandomKeyMaterial` carries: its
/// `@length` minimum is 16 hexadecimal characters, and its `@pattern` admits exactly
/// 16, 32 or 48 of them — so a random key is one, two or three key components.
const RANDOM_KEY_MIN_BYTES: usize = 16 / HEX_CHARACTERS_PER_BYTE;

/// The longest random key that shape carries: its `@length` maximum is 48 hexadecimal
/// characters.
const RANDOM_KEY_MAX_BYTES: usize = 48 / HEX_CHARACTERS_PER_BYTE;

/// One KEK validation, with everything the two random keys are computed from.
pub struct Validation<'a> {
    /// The KEK's modelled `KeyAlgorithm`, which names the cipher it keys.
    pub key_algorithm: &'a str,
    /// The KEK's working material.
    pub material: &'a [u8],
    /// The modelled `RandomKeySendVariantMask` the request names.
    pub variant_mask: &'a str,
}

impl ::std::fmt::Debug for Validation<'_> {
    /// Names the algorithm and the variant, and never the key material.
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("Validation")
            .field("key_algorithm", &self.key_algorithm)
            .field("variant_mask", &self.variant_mask)
            .field("material", &format_args!("<redacted>"))
            .finish()
    }
}

/// The pair of random keys one KEK validation answers, each as the uppercase hex the
/// modelled `As2805RandomKeyMaterial` admits.
#[derive(Clone, PartialEq, Eq)]
pub struct RandomKeys {
    /// The random key send (KRs): the random key encrypted under the KEK's variant.
    pub random_key_send: String,
    /// The random key receive (KRr): the INVERSE of that random key, encrypted under
    /// the same variant.
    pub random_key_receive: String,
}

impl ::std::fmt::Debug for RandomKeys {
    /// Reports the lengths and never the values, both of which the model marks
    /// `@sensitive`.
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("RandomKeys")
            .field(
                "random_key_send",
                &format_args!("<{} characters>", self.random_key_send.len()),
            )
            .field(
                "random_key_receive",
                &format_args!("<{} characters>", self.random_key_receive.len()),
            )
            .finish()
    }
}

impl Validation<'_> {
    /// The cipher this validation encrypts a random key under: the KEK keyed by its own
    /// material with the named variant applied, or the reason it keys none.
    fn cipher(&self) -> Result<BlockCipher, String> {
        let variant = self.variant_material()?;
        BlockCipher::new(self.key_algorithm, &variant).ok_or_else(|| {
            format!(
                "KeyAlgorithm {} is not valid for AS2805 KEK validation.",
                self.key_algorithm
            )
        })
    }

    /// The KEK's material with the request's variant applied: the mask XORed into the
    /// leading bytes of every eight-byte component of the key, so each component of a
    /// double- or triple-length key carries the variant the standard puts on it.
    ///
    /// The same construction the OTHER plane of this service forms an AS 2805 key
    /// cryptogram under (`key_export::as2805_varianted_key`), which applies a
    /// single-byte variant constant to each component's leading byte. That one is
    /// private to the crate that owns the key store and takes one byte, where the mask
    /// catalog this operation names reaches two; the two readings agree on the
    /// standard's construction.
    fn variant_material(&self) -> Result<Vec<u8>, String> {
        let mask: &[u8] = match self.variant_mask {
            VARIANT_MASK_82 => &VARIANT_82,
            VARIANT_MASK_82C0 => &VARIANT_82C0,
            other => {
                return Err(format!(
                    "RandomKeySendVariantMask {other} is not valid for AS2805 KEK validation."
                ))
            }
        };
        let mut variant = self.material.to_vec();
        for component in variant.chunks_mut(KEY_COMPONENT_BYTES) {
            for (byte, masked) in component.iter_mut().zip(mask.iter()) {
                *byte ^= masked;
            }
        }
        Ok(variant)
    }
}

/// The random keys of a KEK validation REQUEST: a random key of the length
/// `derive_key_algorithm` names — capped by `random_key_max_length` when the request
/// names one — drawn here and answered encrypted, beside its inverse.
///
/// The random key is DRAWN rather than computed, because it is the challenge the
/// partner node answers: a value either node could derive from the request would prove
/// nothing about the key the other holds.
pub fn kek_validation_request(
    validation: &Validation<'_>,
    derive_key_algorithm: &str,
    random_key_max_length: Option<&str>,
) -> Result<RandomKeys, String> {
    let cipher = validation.cipher()?;
    let length = random_key_length(derive_key_algorithm, random_key_max_length)?;
    whole_components(&cipher, validation.key_algorithm, length)?;
    let mut random_key = vec![0u8; length];
    ::rand::rng().fill_bytes(&mut random_key);
    Ok(random_keys(&cipher, &random_key))
}

/// The random keys of a KEK validation RESPONSE: the random key the incoming
/// `random_key_send` carries, recovered under this node's own KEK, and answered with
/// its inverse encrypted under the same key.
///
/// The random key send this answers with is the incoming one re-stated, because that is
/// the challenge the response was computed over — a response naming a different one
/// would not be a response to this request.
///
/// The incoming value's own LENGTH is a modelled rule rather than one restated here:
/// `KekValidationResponse$RandomKeySend` carries `As2805RandomKeyMaterial`'s `@length`
/// and `@pattern`, so a value that is not 16, 32 or 48 hexadecimal characters is
/// already refused at the boundary (`crate::service::validation`) and never reaches
/// this computation. What IS decided here is what the KEK can encipher: a random key
/// the named key's own cipher block does not divide.
pub fn kek_validation_response(
    validation: &Validation<'_>,
    random_key_send: &str,
) -> Result<RandomKeys, String> {
    let cipher = validation.cipher()?;
    let Ok(sent) = hex::decode(random_key_send) else {
        return Err("RandomKeySend must be hexadecimal.".to_string());
    };
    whole_components(&cipher, validation.key_algorithm, sent.len())?;
    let random_key = each_block(&cipher, &sent, |cipher, block| cipher.decrypt_block(block));
    Ok(random_keys(&cipher, &random_key))
}

/// The pair `random_key` answers under `cipher`: the random key encrypted, and its
/// one's complement — the inverted value the partner node sends back — encrypted under
/// the same key.
fn random_keys(cipher: &BlockCipher, random_key: &[u8]) -> RandomKeys {
    let inverted: Vec<u8> = random_key.iter().map(|byte| !byte).collect();
    RandomKeys {
        random_key_send: encrypted(cipher, random_key),
        random_key_receive: encrypted(cipher, &inverted),
    }
}

/// `data` encrypted under `cipher`, component by component, as the uppercase hex the
/// modelled random key material admits. Key material is enciphered a block at a time
/// under the key encrypting key, so the ciphertext of a random key is the ciphertext of
/// each of its components and nothing is chained across them.
fn encrypted(cipher: &BlockCipher, data: &[u8]) -> String {
    hex::encode_upper(each_block(cipher, data, |cipher, block| {
        cipher.encrypt_block(block);
    }))
}

/// How many bytes of random key `derive_key_algorithm` establishes, capped by the
/// maximum the request names, or the reason it establishes none this exchange carries.
///
/// The length is the KEY LENGTH of the algorithm the two nodes are establishing a key
/// for, since the random key stands in for that key; an algorithm whose key is not one,
/// two or three components long is not a key this exchange can carry, whatever maximum
/// the request names.
fn random_key_length(
    derive_key_algorithm: &str,
    random_key_max_length: Option<&str>,
) -> Result<usize, String> {
    let Some(key_length) = material_len(derive_key_algorithm) else {
        return Err(format!(
            "DeriveKeyAlgorithm {derive_key_algorithm} is not valid for AS2805 KEK validation."
        ));
    };
    if !carried(key_length) {
        return Err(format!(
            "DeriveKeyAlgorithm {derive_key_algorithm} names a {key_length}-byte key, which is \
             not a random key length AS2805 KEK validation exchanges."
        ));
    }
    let Some(maximum) = random_key_max_length else {
        return Ok(key_length);
    };
    let Some(capped) = max_length(maximum) else {
        return Err(format!(
            "RandomKeyMaxLength {maximum} is not valid for AS2805 KEK validation."
        ));
    };
    Ok(key_length.min(capped))
}

/// Whether a random key of `length` bytes is one the modelled `As2805RandomKeyMaterial`
/// carries: a whole number of key components, between its published bounds.
fn carried(length: usize) -> bool {
    (RANDOM_KEY_MIN_BYTES..=RANDOM_KEY_MAX_BYTES).contains(&length)
        && length.is_multiple_of(KEY_COMPONENT_BYTES)
}

/// The number of bytes one modelled `RandomKeyMaxLength` caps a random key at, or
/// `None` when it names no length this exchange knows.
///
/// The names are matched exactly
/// (`smithy_query(query="shape",shape="RandomKeyMaxLength")`: BYTES_8, BYTES_16,
/// BYTES_24), so a value the model gains later is refused rather than capped at a
/// plausible-looking length.
fn max_length(name: &str) -> Option<usize> {
    let bytes = match name {
        "BYTES_8" => 8,
        "BYTES_16" => 16,
        "BYTES_24" => 24,
        _ => return None,
    };
    Some(bytes)
}

/// Refuse a random key that is not a whole number of the KEK's own cipher blocks: key
/// material is enciphered block by block, so a key encrypting key whose block is wider
/// than the random key — or does not divide it — enciphers no such key at all.
///
/// The refusal states the requirement in the unit the caller counts a random key in,
/// hexadecimal characters, because that is the form `As2805RandomKeyMaterial` carries.
fn whole_components(cipher: &BlockCipher, key_algorithm: &str, length: usize) -> Result<(), String> {
    if length == 0 || !length.is_multiple_of(cipher.block_len()) {
        return Err(format!(
            "A random key for AS2805 KEK validation under KeyAlgorithm {key_algorithm} must be a \
             multiple of {} hexadecimal characters.",
            cipher.block_len() * HEX_CHARACTERS_PER_BYTE
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{kek_validation_request, kek_validation_response, Validation};

    /// Working material of `length` bytes, which is all these cases need of a KEK: the
    /// computation is a function of the bytes and nothing about where they came from.
    fn material(length: usize) -> Vec<u8> {
        (0..length).map(|index| u8::try_from(index * 7 % 251).unwrap_or(1)).collect()
    }

    /// RULE: the response to a request's random key send computes the SAME random key
    /// receive the request answered with, under every variant mask and every random key
    /// length the exchange carries — that identity is what lets the initiating node
    /// check its partner's answer.
    #[test]
    fn a_response_recomputes_the_random_key_receive_of_the_request_it_answers() {
        // (case, the KEK's algorithm, the key being established, the variant mask)
        let rows: &[(&str, &str, &str, &str)] = &[
            ("one component", "TDES_2KEY", "TDES_2KEY", "VARIANT_MASK_82"),
            ("three components", "TDES_3KEY", "TDES_3KEY", "VARIANT_MASK_82C0"),
            ("an AES key encrypting key", "AES_256", "AES_128", "VARIANT_MASK_82"),
        ];
        for (case, key_algorithm, derive_key_algorithm, variant_mask) in rows {
            let material = material(match *key_algorithm {
                "TDES_2KEY" => 16,
                "TDES_3KEY" => 24,
                _ => 32,
            });
            let validation = Validation {
                key_algorithm,
                material: &material,
                variant_mask,
            };
            let requested = kek_validation_request(&validation, derive_key_algorithm, None)
                .unwrap_or_else(|refusal| panic!("case {case:?}: the request was refused: {refusal}"));
            let answered = kek_validation_response(&validation, &requested.random_key_send)
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: the response was refused: {refusal}")
                });
            assert_eq!(
                answered, requested,
                "case {case:?}: expected the response to recompute the request's pair, got \
                 {answered:?} against {requested:?}"
            );
        }
    }

    /// RULE: the random key is DRAWN, so two requests under the same key and mask do
    /// not answer the same random key send.
    #[test]
    fn each_request_draws_its_own_random_key() {
        let material = material(16);
        let validation = Validation {
            key_algorithm: "TDES_2KEY",
            material: &material,
            variant_mask: "VARIANT_MASK_82",
        };
        let first = kek_validation_request(&validation, "TDES_2KEY", None)
            .expect("the first request is served");
        let again = kek_validation_request(&validation, "TDES_2KEY", None)
            .expect("the second request is served");
        assert_ne!(
            first.random_key_send, again.random_key_send,
            "case {:?}: expected two draws to differ, got {first:?} twice",
            "two requests under one key"
        );
    }
}
