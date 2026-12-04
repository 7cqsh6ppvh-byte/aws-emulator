// SPDX-License-Identifier: CC0-1.0

//! What a MySQL column's CHARACTER SET can HOLD, and the bytes of a character it cannot.
//!
//! A MySQL column has a character set of its own — the one its declaration names, else its
//! table's, else its database's, else the server's ("Character Set and Collation Assignment")
//! — and that character set is the REPERTOIRE of the column: "the repertoire of a character set
//! is the collection of characters in the set". A write of text outside it is not a value the
//! column can hold, so the server refuses the statement rather than storing something else:
//! `ER_TRUNCATED_WRONG_VALUE_FOR_FIELD` (1366), `Incorrect string value: '<bytes>' for column
//! '<name>' at row <n>` ([`super::mysql_strict_mode`], which is where that refusal is worded).
//!
//! The repertoires are the ones the Reference Manual publishes for each set:
//!
//! * `utf8mb4` — "supports supplementary characters": every character Unicode has;
//! * `utf8mb3`, under its old name `utf8` — "supports only BMP characters", so no character
//!   outside the Basic Multilingual Plane, which is exactly the class a four-byte UTF-8
//!   character falls in;
//! * `latin1` — "the same as the Windows cp1252 character set", whose repertoire is read by the
//!   maintained encoding crate rather than written out here;
//! * `ascii` — "US ASCII", the 7-bit repertoire;
//! * `binary` — bytes rather than characters, which holds anything.
//!
//! A character set this does not carry bounds nothing: the column is left to hold whatever the
//! client wrote, because an emulator that refused on a repertoire it does not know would refuse
//! text the real engine stores.

/// `utf8`, which MySQL 8.0 renamed `utf8mb3`: "the old name for this character set is utf8".
const UTF8MB3_OLD_NAME: &str = "utf8";

/// The character sets whose repertoire is every character Unicode has.
const EVERY_CHARACTER: [&str; 4] = ["utf8mb4", "utf16", "utf32", "binary"];

/// The character sets whose repertoire is the Basic Multilingual Plane alone.
const BMP_ONLY: [&str; 2] = ["utf8mb3", "ucs2"];

/// The character set whose repertoire is 7-bit US ASCII.
const SEVEN_BIT: &str = "ascii";

/// The character set whose repertoire is Windows cp1252's.
const CP1252: &str = "latin1";

/// The highest code point of the Basic Multilingual Plane, which is what `utf8mb3` holds.
const LAST_BMP_CODE_POINT: u32 = 0xFFFF;

/// The highest code point of US ASCII.
const LAST_ASCII_CODE_POINT: u32 = 0x7F;

/// The FIRST character of `value` the character set `charset` cannot hold, with the byte index
/// it starts at — or `None` where the set holds every character of the value, and for a
/// character set whose repertoire this does not carry.
#[must_use]
pub fn first_character_outside(charset: &str, value: &str) -> Option<(usize, char)> {
    outside(charset, value).next()
}

/// `value` as the column HOLDS it where the write is not refused: every character the set
/// cannot hold replaced by `?`.
///
/// That is the conversion a MySQL server makes when it is not in strict mode: the value is
/// converted to the column's character set, "characters that cannot be represented are
/// replaced with `?`", and the server reports what it did as a warning
/// ([`super::mysql_strict_mode`]).
///
/// ONE PASS over the value, deciding each character on its own: the repertoire is resolved once
/// before the pass, so the work is linear in the value whatever share of it the set cannot hold.
#[must_use]
pub fn held_in(charset: &str, value: &str) -> String {
    /// The character a MySQL server stores in place of one the column's set cannot hold.
    const REPLACEMENT: char = '?';

    let Some(repertoire) = repertoire_of(charset) else {
        return value.to_string();
    };
    value
        .chars()
        .map(|character| match repertoire.holds(character) {
            true => character,
            false => REPLACEMENT,
        })
        .collect()
}

/// WHICH characters a character set holds, as the repertoires above state them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repertoire {
    /// Every character Unicode has.
    Everything,
    /// The Basic Multilingual Plane alone.
    BasicMultilingualPlane,
    /// 7-bit US ASCII.
    SevenBit,
    /// Windows cp1252's, read by the maintained encoding crate.
    Cp1252,
}

impl Repertoire {
    /// Whether this repertoire holds `character`.
    fn holds(self, character: char) -> bool {
        match self {
            Self::Everything => true,
            Self::BasicMultilingualPlane => u32::from(character) <= LAST_BMP_CODE_POINT,
            Self::SevenBit => u32::from(character) <= LAST_ASCII_CODE_POINT,
            Self::Cp1252 => cp1252_holds(character),
        }
    }
}

/// The repertoire of the character set `charset`, or `None` for a set whose repertoire this
/// does not carry — which bounds nothing.
fn repertoire_of(charset: &str) -> Option<Repertoire> {
    let charset = resolved(charset);
    if EVERY_CHARACTER
        .iter()
        .any(|known| charset.eq_ignore_ascii_case(known))
    {
        return Some(Repertoire::Everything);
    }
    if BMP_ONLY
        .iter()
        .any(|known| charset.eq_ignore_ascii_case(known))
    {
        return Some(Repertoire::BasicMultilingualPlane);
    }
    if charset.eq_ignore_ascii_case(SEVEN_BIT) {
        return Some(Repertoire::SevenBit);
    }
    charset
        .eq_ignore_ascii_case(CP1252)
        .then_some(Repertoire::Cp1252)
}

/// Every character of `value` the character set `charset` cannot hold, in the order they
/// appear, each with the byte index it starts at.
fn outside<'v>(charset: &str, value: &'v str) -> impl Iterator<Item = (usize, char)> + 'v {
    let repertoire = repertoire_of(charset);
    value.char_indices().filter(move |(_, character)| {
        repertoire.is_some_and(|repertoire| !repertoire.holds(*character))
    })
}

/// The character set's own name: the set `charset` names, under the name the Reference Manual
/// publishes it as.
fn resolved(charset: &str) -> &str {
    match charset.trim().eq_ignore_ascii_case(UTF8MB3_OLD_NAME) {
        true => "utf8mb3",
        false => charset.trim(),
    }
}

/// Whether Windows cp1252 holds `character`, read by the maintained encoding crate: a character
/// the encoder cannot map is one the repertoire has not got.
fn cp1252_holds(character: char) -> bool {
    let mut written = [0u8; 4];
    let (_, _, unmappable) = ::encoding_rs::WINDOWS_1252.encode(character.encode_utf8(&mut written));
    !unmappable
}

/// The bytes of `character` as a MySQL server prints them in the refusal it names them in:
/// each byte of its UTF-8 encoding as `\xHH`, which is the form `Incorrect string value`
/// carries.
#[must_use]
pub fn escaped_bytes(character: char) -> String {
    let mut written = [0u8; 4];
    character
        .encode_utf8(&mut written)
        .as_bytes()
        .iter()
        .map(|byte| format!("\\x{byte:02X}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the repertoire table: the case, the character set, the value, and the first
    /// character of it the set cannot hold.
    type RepertoireRow<'a> = (&'a str, &'a str, &'a str, Option<char>);

    /// One row of the conversion table: the case, the character set, the value, and the value
    /// the column holds.
    type ConversionRow<'a> = (&'a str, &'a str, &'a str, &'a str);

    /// The rows span what the rule generalises over: which set it is (every one named above,
    /// including `utf8`'s old spelling and a set this does not carry), and which class of
    /// character the value carries — ASCII, a Latin-1 letter, a cp1252 punctuation character,
    /// a BMP character outside both, and one outside the BMP.
    ///
    /// Source: the Reference Manual's "Unicode Support" (`utf8mb4` "supports supplementary
    /// characters", `utf8mb3` "supports only BMP characters") and "West European Character
    /// Sets" (`latin1` "is the same as the Windows cp1252 character set").
    #[test]
    fn each_character_set_holds_the_characters_of_its_own_repertoire() {
        let rows: &[RepertoireRow<'_>] = &[
            ("utf8mb4 holds a character outside the BMP", "utf8mb4", "a 😀 b", None),
            ("utf8mb3 does not", "utf8mb3", "a 😀 b", Some('😀')),
            ("nor does it under its old name", "utf8", "a 😀 b", Some('😀')),
            ("utf8mb3 holds a BMP character", "utf8mb3", "a 漢 b", None),
            ("latin1 does not hold a BMP character outside cp1252", "latin1", "a 漢 b", Some('漢')),
            ("latin1 holds a Latin-1 letter", "latin1", "Grüße", None),
            // cp1252 carries the punctuation Latin-1 has not got, which is why the set is read
            // by the encoder rather than by a code-point range.
            ("latin1 holds the cp1252 euro sign", "latin1", "12 €", None),
            ("latin1 holds the cp1252 curly quote", "latin1", "it’s", None),
            ("latin1 does not hold a character outside the BMP", "latin1", "😀", Some('😀')),
            ("ascii holds 7-bit text", "ascii", "plain text 123", None),
            ("ascii does not hold a Latin-1 letter", "ascii", "Grüße", Some('ü')),
            ("ascii does not hold a character outside the BMP", "ascii", "😀", Some('😀')),
            ("binary holds any character", "binary", "😀 漢 ü", None),
            ("a set whose repertoire this does not carry bounds nothing", "koi8r", "😀", None),
            ("an empty value carries no character outside any set", "ascii", "", None),
        ];
        for (case, charset, value, expected) in rows {
            let found = first_character_outside(charset, value).map(|(_, found)| found);
            assert_eq!(
                found, *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    /// RULE: the bytes a refusal names are the UTF-8 bytes of the offending character, each
    /// written as `\xHH`.
    ///
    /// The rows span the byte lengths UTF-8 carries a character in: one, two, three and four.
    #[test]
    fn the_bytes_a_refusal_names_are_the_characters_own() {
        let rows: &[(&str, char, &str)] = &[
            ("a one-byte character", 'a', "\\x61"),
            ("a two-byte character", 'ü', "\\xC3\\xBC"),
            ("a three-byte character", '漢', "\\xE6\\xBC\\xA2"),
            ("a four-byte character", '😀', "\\xF0\\x9F\\x98\\x80"),
        ];
        for (case, character, expected) in rows {
            let found = escaped_bytes(*character);
            assert_eq!(
                found, *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    /// RULE: the first character the set cannot hold is the one the write is refused for, and
    /// the value a server not in strict mode holds is that value with every character the set
    /// cannot hold replaced by `?`.
    #[test]
    fn the_first_character_outside_the_set_is_where_the_value_stops() {
        let value = "ok then 😀 and 漢";
        let (at, character) =
            first_character_outside("utf8mb3", value).expect("the value carries one");
        assert_eq!(
            character, '😀',
            "expected the first character outside the set, got {character:?}"
        );
        assert_eq!(
            &value[..at], "ok then ",
            "expected the text before it, got {:?}",
            &value[..at]
        );
        // The rows span how many characters the set cannot hold and where they sit.
        let rows: &[ConversionRow<'_>] = &[
            ("one character outside the set", "utf8mb3", "ok 😀", "ok ?"),
            ("several of them", "utf8mb3", "😀 and 😀", "? and ?"),
            ("two in the middle", "ascii", "Grüße", "Gr??e"),
            ("every character outside the set", "ascii", "üö", "??"),
            ("none of them", "latin1", "Grüße", "Grüße"),
            ("a set that holds everything", "utf8mb4", "😀", "😀"),
        ];
        for (case, charset, value, expected) in rows {
            let held = held_in(charset, value);
            assert_eq!(
                held, *expected,
                "case {case:?}: expected {expected:?}, got {held:?}"
            );
        }
    }
}
