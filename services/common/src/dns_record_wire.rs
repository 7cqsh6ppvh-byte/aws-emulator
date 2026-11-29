// SPDX-License-Identifier: CC0-1.0

//! The WIRE form of a hosted zone's record sets: the record a DNS answer carries for one value a
//! record set holds, and the record type a question asks about.
//!
//! A hosted zone holds a record set's values as the API takes them — a text value per record,
//! under a type keyword (`ResourceRecordSet$Type`) and a TTL — while a DNS answer carries a
//! RESOURCE RECORD whose data is the type's own binary form. Reading the one into the other is
//! the same reading wherever a zone of this emulator is answered out of: the resolver of a VPC
//! answering out of the private zones associated with it, and the authoritative name servers a
//! public zone is served by ([`crate::authoritative_dns`]). It lives here, once, so two
//! answers of the same record set cannot carry different bytes.
//!
//! The types below are the ones a zone's answers are carried in; a value of any other type is
//! answered with no record at all rather than with bytes guessed for it, which is what a client
//! reads as a name that carries no record of the type asked about. A value that is not of its
//! own type — which a zone's own write path refuses — is left out the same way.
//!
//! The messages themselves are read and written by the `simple-dns` crate, so what travels is a
//! real DNS exchange rather than a shape of this module's own. Beside the records it carries the
//! RESPONSE CODES an answer is given ([`RESPONSE_NO_ERROR`]) and the one write of one into a
//! built message ([`write_response_code`]), which the crate itself exposes no setter for.

use ::std::net::{Ipv4Addr, Ipv6Addr};

use ::simple_dns::rdata::{RData, A, AAAA, CNAME, MX, NS, PTR, SOA, SRV, TXT};
use ::simple_dns::{Name, ResourceRecord, CLASS, QTYPE, TYPE};

/// The RESPONSE CODES a DNS answer carries, as RFC 1035 §4.1.1 numbers them: no error, a server
/// failure (what a resolver answers for a question it cannot have answered), a name that does not
/// exist, a query the server does not implement, and one it will not perform.
///
/// One reading of the numbers for every DNS answer of this tree, beside the one write of them
/// into a built message ([`write_response_code`]).
pub const RESPONSE_NO_ERROR: u8 = 0;
/// See [`RESPONSE_NO_ERROR`].
pub const RESPONSE_SERVER_FAILURE: u8 = 2;
/// See [`RESPONSE_NO_ERROR`].
pub const RESPONSE_NAME_ERROR: u8 = 3;
/// See [`RESPONSE_NO_ERROR`].
pub const RESPONSE_NOT_IMPLEMENTED: u8 = 4;
/// See [`RESPONSE_NO_ERROR`].
pub const RESPONSE_REFUSED: u8 = 5;

/// Write `code` into the RESPONSE CODE field of the already-built message `bytes`, and answer
/// whether there was a header to write it into.
///
/// The field is the low four bits of the second flag byte of the message header (RFC 1035
/// §4.1.1). The `simple-dns` crate writes every other field of a reply and reads this one back
/// (`Packet::rcode`), but exposes no setter for it, so it is written here over the header the
/// crate itself built — once, for every answer path of this tree, so two of them cannot disagree
/// about the header encoding.
#[must_use]
pub fn write_response_code(bytes: &mut [u8], code: u8) -> bool {
    match bytes.get_mut(3) {
        Some(flags) => {
            *flags = (*flags & 0xF0) | (code & 0x0F);
            true
        }
        None => false,
    }
}

/// The record type a question asks about, as a record set spells one
/// (`ResourceRecordSet$Type`) — and `None` for a question about a type no record set of a zone
/// carries, which no zone here holds a record of.
#[must_use]
pub fn record_type_keyword(kind: QTYPE) -> Option<&'static str> {
    match kind {
        QTYPE::TYPE(TYPE::A) => Some("A"),
        QTYPE::TYPE(TYPE::AAAA) => Some("AAAA"),
        QTYPE::TYPE(TYPE::CNAME) => Some("CNAME"),
        QTYPE::TYPE(TYPE::NS) => Some("NS"),
        QTYPE::TYPE(TYPE::PTR) => Some("PTR"),
        QTYPE::TYPE(TYPE::TXT) => Some("TXT"),
        QTYPE::TYPE(TYPE::MX) => Some("MX"),
        QTYPE::TYPE(TYPE::SOA) => Some("SOA"),
        QTYPE::TYPE(TYPE::SRV) => Some("SRV"),
        _other => None,
    }
}

/// The ANSWER RECORD one value of a record set is carried in: the owner name the answer reports
/// it under, the record set's TTL, and the value in its type's own binary form.
///
/// `None` for a value this module carries no form of ([`record_data`]).
#[must_use]
pub fn resource_record(
    name: &str,
    record_type: &str,
    ttl: i64,
    value: &str,
) -> Option<ResourceRecord<'static>> {
    let owner = Name::new(name).ok()?.into_owned();
    // A record set's TTL is held as the model declares it (`ResourceRecordSet$TTL`, 0..172800),
    // and the header field it is written into is an unsigned 32-bit count of seconds.
    let ttl = u32::try_from(ttl).unwrap_or(0);
    Some(ResourceRecord::new(
        owner,
        CLASS::IN,
        ttl,
        record_data(record_type, value)?,
    ))
}

/// The binary form of ONE value of a record set of type `record_type`, and `None` for a value
/// that is not one of that type and for a type this module carries no form of.
#[must_use]
pub fn record_data(record_type: &str, value: &str) -> Option<RData<'static>> {
    let value = value.trim();
    let data = match record_type.trim().to_ascii_uppercase().as_str() {
        "A" => RData::A(A {
            address: u32::from(value.parse::<Ipv4Addr>().ok()?),
        }),
        "AAAA" => RData::AAAA(AAAA {
            address: u128::from(value.parse::<Ipv6Addr>().ok()?),
        }),
        "CNAME" => RData::CNAME(CNAME(Name::new(value).ok()?.into_owned())),
        "NS" => RData::NS(NS(Name::new(value).ok()?.into_owned())),
        "PTR" => RData::PTR(PTR(Name::new(value).ok()?.into_owned())),
        "TXT" => RData::TXT(text_strings(value)?),
        // "<preference> <exchange>" is the one form an `MX` value takes.
        "MX" => {
            let (preference, exchange) = value.split_once(char::is_whitespace)?;
            RData::MX(MX {
                preference: preference.trim().parse().ok()?,
                exchange: Name::new(exchange.trim()).ok()?.into_owned(),
            })
        }
        // "<priority> <weight> <port> <target>", the one form an `SRV` value takes.
        "SRV" => {
            let mut fields = value.split_whitespace();
            RData::SRV(SRV {
                priority: fields.next()?.parse().ok()?,
                weight: fields.next()?.parse().ok()?,
                port: fields.next()?.parse().ok()?,
                target: Name::new(fields.next()?).ok()?.into_owned(),
            })
        }
        // "<primary name server> <responsible mailbox> <serial> <refresh> <retry> <expire>
        // <minimum>", the one form an `SOA` value takes (RFC 1035 §3.3.13).
        "SOA" => {
            let mut fields = value.split_whitespace();
            RData::SOA(SOA {
                mname: Name::new(fields.next()?).ok()?.into_owned(),
                rname: Name::new(fields.next()?).ok()?.into_owned(),
                serial: fields.next()?.parse().ok()?,
                refresh: fields.next()?.parse().ok()?,
                retry: fields.next()?.parse().ok()?,
                expire: fields.next()?.parse().ok()?,
                minimum: fields.next()?.parse().ok()?,
            })
        }
        _other => return None,
    };
    Some(data)
}

/// The CHARACTER STRINGS one `TXT` value carries: a record set holds them quoted, which is how
/// the API takes and reports them, and a value may carry several beside one another ("a TXT
/// record contains one or more strings"), each of which is a string of its own on the wire.
///
/// A value carrying no quotes at all is the one string it spells. `None` for a value no `TXT`
/// record can carry — one whose strings are past the 255 octets a character string can hold.
fn text_strings(value: &str) -> Option<TXT<'static>> {
    let mut text = TXT::new();
    let mut rest = value.trim();
    if !rest.starts_with('"') {
        return text.with_string(rest).ok().map(TXT::into_owned);
    }
    while let Some(after_quote) = rest.strip_prefix('"') {
        let (string, remainder) = after_quote.split_once('"')?;
        text = text.with_string(string).ok()?;
        rest = remainder.trim_start();
    }
    // Text after the last closing quote belongs to no string: the value is not the quoted form
    // it opened with, and nothing here reads it as one.
    rest.is_empty().then(|| text.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: one value of a record set is carried in its own type's binary form, and a value
    /// that is not of its type carries no record at all.
    ///
    /// The rows span the types a zone's answers are carried in and the forms a value is written
    /// in: an address of each family, a name, a quoted text value, a text value carrying two
    /// strings beside one another, the two multi-field forms, and a value of the wrong form for
    /// its type.
    #[test]
    fn a_value_is_carried_in_the_form_of_its_own_type() {
        // (case, the type keyword, the value, whether it is carried at all)
        let rows: &[(&str, &str, &str, bool)] = &[
            ("an IPv4 address", "A", "192.0.2.10", true),
            ("an IPv6 address", "AAAA", "2001:db8::5", true),
            ("a name a CNAME stands for", "CNAME", "target.example.com", true),
            ("a name server", "NS", "ns-1.awsdns-00.com.", true),
            ("a reverse name", "PTR", "host.example.com.", true),
            ("a quoted text value", "TXT", "\"v=spf1 include:example.com ~all\"", true),
            ("one carrying two strings", "TXT", "\"first\" \"second\"", true),
            ("an unquoted text value", "TXT", "v=DKIM1", true),
            ("a mail exchange", "MX", "10 inbound.example.com.", true),
            ("a service record", "SRV", "1 10 443 service.example.com.", true),
            (
                "a zone's own authority",
                "SOA",
                "ns-1.awsdns-00.com. hostmaster.example.com. 1 7200 900 1209600 86400",
                true,
            ),
            // The type is spelled as a question may spell it; the keyword is read case-folded.
            ("a type spelled in lower case", "a", "192.0.2.11", true),
            ("an address value that is no address", "A", "not-an-address", false),
            ("an MX value carrying no exchange", "MX", "10", false),
            ("an MX value whose preference is no number", "MX", "high mail.example.com", false),
            ("a text value left open", "TXT", "\"unterminated", false),
            ("a type no record set of a zone carries", "HINFO", "anything", false),
        ];
        for (case, record_type, value, carried) in rows {
            let read = record_data(record_type, value);
            assert_eq!(
                read.is_some(),
                *carried,
                "case {case:?}: expected the value to be carried: {carried}, got {read:?}"
            );
        }
    }

    /// RULE: the record a value is carried in reports the owner name and TTL the record set
    /// holds it under.
    #[test]
    fn the_record_carries_the_name_and_ttl_of_its_record_set() {
        let record = resource_record("api.example.com", "A", 300, "192.0.2.10")
            .expect("an address value is carried");
        assert_eq!(
            record.name.to_string(),
            "api.example.com",
            "the record is reported under the record set's own name, got {record:?}"
        );
        assert_eq!(
            record.ttl, 300,
            "the record carries the record set's TTL, got {record:?}"
        );
        assert!(
            resource_record("api.example.com", "A", -1, "192.0.2.10")
                .is_some_and(|record| record.ttl == 0),
            "a TTL outside what the wire field can hold is carried as none at all"
        );
    }

    /// RULE: a question names the record type a record set spells, and a question about a type
    /// no record set of a zone carries names none.
    #[test]
    fn a_question_names_the_type_a_record_set_spells() {
        // (case, the type a question asks about, the keyword it names)
        let rows: &[(&str, QTYPE, Option<&str>)] = &[
            ("an address question", QTYPE::TYPE(TYPE::A), Some("A")),
            ("an IPv6 address question", QTYPE::TYPE(TYPE::AAAA), Some("AAAA")),
            ("an alias question", QTYPE::TYPE(TYPE::CNAME), Some("CNAME")),
            ("a delegation question", QTYPE::TYPE(TYPE::NS), Some("NS")),
            ("a mail question", QTYPE::TYPE(TYPE::MX), Some("MX")),
            ("a text question", QTYPE::TYPE(TYPE::TXT), Some("TXT")),
            ("an authority question", QTYPE::TYPE(TYPE::SOA), Some("SOA")),
            ("a service question", QTYPE::TYPE(TYPE::SRV), Some("SRV")),
            ("a question about every type", QTYPE::ANY, None),
        ];
        for (case, kind, expected) in rows {
            let named = record_type_keyword(*kind);
            assert_eq!(
                named, *expected,
                "case {case:?}: expected {expected:?}, got {named:?}"
            );
        }
    }
}
