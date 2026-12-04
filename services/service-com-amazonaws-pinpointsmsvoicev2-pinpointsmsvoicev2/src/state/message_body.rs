// SPDX-License-Identifier: CC0-1.0

//! How a text message's BODY is carried: which alphabet it is encoded in, and how many
//! message parts it occupies.
//!
//! A message-sending event reports both, because they are what a send is measured and
//! charged in: "SMS throughput limits are measured in Message Parts per Second (MPS)"
//! (`SendTextMessage`), so a client reading its event destination learns how many parts its
//! body cost and which encoding that count is in.
//!
//! Neither is a value anybody supplies: both follow from the body's own characters.
//!
//! * A body every character of which the GSM 7-bit default alphabet carries is sent in that
//!   alphabet ([`GSM_ENCODING`]), one septet per character and two for a character of the
//!   alphabet's extension table. A body carrying any other character cannot be written in it
//!   at all, so it is sent as UCS-2 ([`UNICODE_ENCODING`]), two octets per UTF-16 code unit.
//! * One message part carries 140 octets of user data, which is 160 septets or 70 UCS-2 code
//!   units; a body that does not fit is split, and each part of a split message spends 6 of
//!   those octets on the header that says which part it is, leaving 153 septets or 67 code
//!   units.
//!
//! Sources: the GSM 7-bit default alphabet and its extension table are GSM 03.38 / 3GPP TS
//! 23.038's; the 140-octet user-data length of one short message and the 6-octet
//! concatenation header are 3GPP TS 23.040's.

/// The `messageEncoding` of a body the GSM 7-bit default alphabet carries.
pub const GSM_ENCODING: &str = "GSM";

/// The `messageEncoding` of a body it does not ([`GSM_ENCODING`]).
pub const UNICODE_ENCODING: &str = "UNICODE";

/// Every character of the GSM 7-bit default alphabet, each one septet.
///
/// Source: the "GSM 7 bit default alphabet" table of GSM 03.38 / 3GPP TS 23.038, in its own
/// order (`@` at 0x00), carriage return and line feed included.
const DEFAULT_ALPHABET: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞÆæßÉ \
                                !\"#¤%&'()*+,-./0123456789:;<=>?\
                                ¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§\
                                ¿abcdefghijklmnopqrstuvwxyzäöñüà";

/// Every character of that alphabet's EXTENSION table, each TWO septets: the escape septet
/// that selects the table, and the character's own.
///
/// Source: the "GSM 7 bit default alphabet extension table" of the same standard.
const EXTENSION_TABLE: &str = "^{}\\[~]|€";

/// The septets one message part carries when it is the WHOLE message: 140 octets of user
/// data, at 7 bits each.
const SINGLE_PART_SEPTETS: usize = 160;

/// The septets one part of a SPLIT message carries: the 6 octets of the concatenation header
/// leave 134 octets, which is 153 septets.
const CONCATENATED_PART_SEPTETS: usize = 153;

/// The UCS-2 code units one message part carries when it is the whole message: 140 octets at
/// two octets each.
const SINGLE_PART_UNITS: usize = 70;

/// The UCS-2 code units one part of a SPLIT message carries: 134 octets at two octets each.
const CONCATENATED_PART_UNITS: usize = 67;

/// The `messageEncoding` `body` is sent in: the GSM 7-bit default alphabet where it carries
/// every one of the body's characters, and UCS-2 otherwise.
#[must_use]
pub fn encoding(body: &str) -> &'static str {
    if septets(body).is_some() {
        GSM_ENCODING
    } else {
        UNICODE_ENCODING
    }
}

/// How many message parts `body` occupies, in the encoding it is sent in
/// ([`encoding`]).
///
/// A body that fits in one part is one part; a longer one is split into as many parts as the
/// concatenated-part capacity needs. An EMPTY body occupies the one part that carries it.
#[must_use]
pub fn parts(body: &str) -> usize {
    let (length, single, concatenated) = match septets(body) {
        Some(septets) => (septets, SINGLE_PART_SEPTETS, CONCATENATED_PART_SEPTETS),
        None => (
            body.encode_utf16().count(),
            SINGLE_PART_UNITS,
            CONCATENATED_PART_UNITS,
        ),
    };
    if length <= single {
        1
    } else {
        length.div_ceil(concatenated)
    }
}

/// How many septets `body` occupies in the GSM 7-bit default alphabet, or `None` when it
/// carries a character that alphabet cannot write at all.
fn septets(body: &str) -> Option<usize> {
    let mut septets = 0;
    for character in body.chars() {
        if DEFAULT_ALPHABET.contains(character) {
            septets += 1;
        } else if EXTENSION_TABLE.contains(character) {
            septets += 2;
        } else {
            return None;
        }
    }
    Some(septets)
}
