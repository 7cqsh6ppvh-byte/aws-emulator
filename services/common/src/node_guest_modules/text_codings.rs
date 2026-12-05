// SPDX-License-Identifier: CC0-1.0

//! The TEXT CODINGS a guest's byte container converts bytes with: hex and base64, in both of
//! base64's alphabets.
//!
//! None of them is written here, and none is written in guest source: each is coding rather
//! than language, and the crates this emulator already links state them (`hex`, `base64`).
//! They live here, once, for the same reason the pure core modules do — two services that run
//! Node.js code must not answer a guest differently about the same documented behaviour — and
//! they are reached from an engine as host functions only because that is where those
//! implementations are, not because a run is given any new reach: a coding name and bytes go
//! in, bytes or text come out, and nothing here opens a file, a socket or an environment.

/// The text `bytes` encode to under `coding`, or `None` when `coding` names no coding this
/// seam carries — the guest's container then reports the encoding as unknown rather than
/// being handed another one's answer.
#[must_use]
pub fn encode(coding: &str, bytes: Vec<u8>) -> Option<String> {
    let encoded = match coding {
        "hex" => ::hex::encode(bytes),
        "base64" => ::base64::Engine::encode(&::base64::engine::general_purpose::STANDARD, bytes),
        // Node writes base64url without padding.
        "base64url" => {
            ::base64::Engine::encode(&::base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
        }
        _ => return None,
    };
    Some(encoded)
}

/// The bytes `text` encodes under `coding`.
///
/// A text that is not that coding decodes to what it holds up to the first character that is
/// not — which is how a Node buffer decodes a partly-valid string — so a decode answers with
/// bytes rather than with a failure.
#[must_use]
pub fn decode(coding: &str, text: &str) -> Option<Vec<u8>> {
    let decoded = match coding {
        "hex" => {
            // Whole bytes only, stopping at the first character that is not a hex digit.
            let digits: String = text
                .chars()
                .take_while(|character| character.is_ascii_hexdigit())
                .collect();
            let whole = digits.len() - (digits.len() % 2);
            ::hex::decode(&digits[..whole]).ok()?
        }
        "base64" | "base64url" => {
            // Both alphabets and an unpadded tail, which is what a Node buffer accepts for
            // either of them.
            let cleaned: String = text
                .chars()
                .filter(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, '+' | '/' | '-' | '_')
                })
                .map(|character| match character {
                    '-' => '+',
                    '_' => '/',
                    other => other,
                })
                .collect();
            // A tail of ONE digit carries no whole byte, and the decoder refuses a length it
            // cannot read: the bytes the text does hold are what it decodes to.
            let whole = cleaned.len() - usize::from(cleaned.len() % 4 == 1);
            ::base64::Engine::decode(
                &::base64::engine::general_purpose::STANDARD_NO_PAD,
                &cleaned[..whole],
            )
            .ok()?
        }
        _ => return None,
    };
    Some(decoded)
}

#[cfg(test)]
mod tests {
    /// RULE: a coding round-trips the bytes it was given, in either alphabet, and a text that
    /// is only partly that coding decodes to the bytes it does hold.
    #[test]
    fn each_coding_round_trips_the_bytes_it_was_given() {
        // (case, the bytes) — the padding cases of base64 (one, two and three bytes) and the
        // two byte values whose base64 digits differ between the standard and the URL
        // alphabet.
        let rows: [(&str, Vec<u8>); 6] = [
            ("no bytes at all", Vec::new()),
            ("one byte", vec![0x01]),
            ("two bytes", vec![0x01, 0x02]),
            ("three bytes", vec![0xfb, 0xff, 0xfe]),
            ("every byte value, once each", (0..=255u8).collect()),
            ("a byte sequence that is no text", vec![0xff, 0xd8, 0xff, 0xe0]),
        ];
        for (case, bytes) in rows {
            for coding in ["hex", "base64", "base64url"] {
                let text = super::encode(coding, bytes.clone())
                    .unwrap_or_else(|| panic!("case {case:?}: {coding} encodes the bytes"));
                let read = super::decode(coding, &text)
                    .unwrap_or_else(|| panic!("case {case:?}: {coding} decodes {text:?}"));
                assert_eq!(
                    read, bytes,
                    "case {case:?}: expected {coding} to round-trip the bytes, got {read:?}"
                );
            }
        }
    }

    /// RULE: a coding this seam does not carry is answered with nothing, so a container
    /// reports the encoding as unknown rather than being handed another coding's answer.
    #[test]
    fn a_coding_the_seam_does_not_carry_answers_with_nothing() {
        for coding in ["", "utf8", "base32", "HEX"] {
            assert!(
                super::encode(coding, vec![1]).is_none() && super::decode(coding, "01").is_none(),
                "coding {coding:?}: expected no answer at all"
            );
        }
    }

    /// RULE: a text that stops being the coding decodes to the bytes it held up to there,
    /// which is how a Node buffer reads a partly-valid string.
    #[test]
    fn a_partly_valid_text_decodes_to_the_bytes_it_holds() {
        // (case, the coding, the text, the bytes it holds)
        let rows: [(&str, &str, &str, Vec<u8>); 6] = [
            ("hex that stops being hex", "hex", "0102zz", vec![0x01, 0x02]),
            ("a hex digit with no pair", "hex", "010", vec![0x01]),
            ("hex that is no hex at all", "hex", "zz", Vec::new()),
            ("padded base64", "base64", "AQID", vec![0x01, 0x02, 0x03]),
            ("base64 with its padding", "base64", "AQI=", vec![0x01, 0x02]),
            ("base64 whose tail carries no byte", "base64", "AQIDB", vec![0x01, 0x02, 0x03]),
        ];
        for (case, coding, text, expected) in rows {
            let read = super::decode(coding, text)
                .unwrap_or_else(|| panic!("case {case:?}: {coding} decodes {text:?}"));
            assert_eq!(
                read, expected,
                "case {case:?}: expected the bytes {text:?} holds, got {read:?}"
            );
        }
    }
}
