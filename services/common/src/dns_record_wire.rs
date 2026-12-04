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
//! The types below are the ones a RECORD SET MAY HOLD: the whole value set the API declares for
//! `ResourceRecordSet$Type`, so every record set a zone can be written with is one a query for
//! its type is answered out of. A value of any other type is answered with no record at all
//! rather than with bytes guessed for it, which is what a client reads as a name that carries no
//! record of the type asked about. A value that is not of its own type — which a zone's own write
//! path refuses — is left out the same way.
//!
//! A type the message crate carries no record form of is carried by its own TYPE code and its own
//! data octets ([`SSHFP_TYPE_CODE`]), which is how a name server carries a record of a type it has
//! no special knowledge of (RFC 3597 §3) — so the record on the wire is the record the type
//! defines either way. A QUESTION naming one of those three types is a question the crate's own
//! reading of a message refuses before it reaches a zone (its type reading is the set it names),
//! so such a record is answered where the whole of a name is (`*`, RFC 1035 §3.2.3) rather than on
//! its own.
//!
//! The messages themselves are read and written by the `simple-dns` crate, so what travels is a
//! real DNS exchange rather than a shape of this module's own. Beside the records it carries the
//! RESPONSE CODES an answer is given ([`RESPONSE_NO_ERROR`]) and the one write of one into a
//! built message ([`write_response_code`]), which the crate itself exposes no setter for.

use ::std::borrow::Cow;
use ::std::net::{Ipv4Addr, Ipv6Addr};

use ::simple_dns::rdata::{
    RData, SVCParam, A, AAAA, CAA, CNAME, DS, HTTPS, MX, NAPTR, NS, NULL, PTR, SOA, SRV, SVCB, TXT,
};
use ::simple_dns::{CharacterString, Name, ResourceRecord, CLASS, QTYPE, TYPE};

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

/// The TYPE code of a record type the message crate carries no record form of, as the RFC that
/// defines that type numbers it: a secure-shell key fingerprint (RFC 4255 §3.1), a TLS
/// association (RFC 6698 §7.1) and a sender policy (RFC 4408 §3, the type `TXT` replaced).
///
/// A record of such a type travels under its own code carrying its own data octets, the form a
/// name server carries a type it has no special knowledge of in (RFC 3597 §3), so what a client
/// reads off the wire is the record the type itself defines.
const SSHFP_TYPE_CODE: u16 = 44;
/// See [`SSHFP_TYPE_CODE`].
const TLSA_TYPE_CODE: u16 = 52;
/// See [`SSHFP_TYPE_CODE`].
const SPF_TYPE_CODE: u16 = 99;

/// The record type a question asks about, as a record set spells one
/// (`ResourceRecordSet$Type`) — and `None` for a question about a type no record set of a zone
/// carries, which no zone here holds a record of.
///
/// Every value of `RRType` a question can name is one of these: a record set may be written of
/// any of them, so a question about any of them is one the zone's own record sets answer.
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
        QTYPE::TYPE(TYPE::CAA) => Some("CAA"),
        QTYPE::TYPE(TYPE::DS) => Some("DS"),
        QTYPE::TYPE(TYPE::NAPTR) => Some("NAPTR"),
        QTYPE::TYPE(TYPE::SVCB) => Some("SVCB"),
        QTYPE::TYPE(TYPE::HTTPS) => Some("HTTPS"),
        // The three the crate carries no record form of name their own code, which is also the
        // one form a question names them in ([`SSHFP_TYPE_CODE`]).
        QTYPE::TYPE(TYPE::Unknown(SSHFP_TYPE_CODE)) => Some("SSHFP"),
        QTYPE::TYPE(TYPE::Unknown(TLSA_TYPE_CODE)) => Some("TLSA"),
        QTYPE::TYPE(TYPE::Unknown(SPF_TYPE_CODE)) => Some("SPF"),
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
        // "<flags> <tag> <value>", the form a certification authority authorization is written
        // in, and its data is the flags octet, the tag as a character string and the value's own
        // octets (RFC 8659 §4.1.1).
        "CAA" => {
            let written = written_fields(value)?;
            let [flags, tag, authorized] = written.as_slice() else {
                return None;
            };
            RData::CAA(CAA {
                flag: flags.parse().ok()?,
                tag: CharacterString::new(tag.as_bytes()).ok()?.into_owned(),
                value: Cow::Owned(authorized.as_bytes().to_vec()),
            })
        }
        // "<key tag> <algorithm> <digest type> <digest>", with the digest written in hexadecimal
        // (RFC 4034 §5.3).
        "DS" => {
            let mut fields = value.split_whitespace();
            RData::DS(DS {
                key_tag: fields.next()?.parse().ok()?,
                algorithm: fields.next()?.parse().ok()?,
                digest_type: fields.next()?.parse().ok()?,
                digest: Cow::Owned(hex_octets(fields)?),
            })
        }
        // "<algorithm> <fingerprint type> <fingerprint>", the fingerprint written in hexadecimal
        // (RFC 4255 §3.2); its data is the two octets followed by the fingerprint itself.
        "SSHFP" => {
            let mut fields = value.split_whitespace();
            let mut octets = vec![fields.next()?.parse().ok()?, fields.next()?.parse().ok()?];
            octets.extend(hex_octets(fields)?);
            RData::NULL(SSHFP_TYPE_CODE, NULL::new(&octets).ok()?.into_owned())
        }
        // "<certificate usage> <selector> <matching type> <certificate association data>", the
        // association data written in hexadecimal (RFC 6698 §2.2); its data is the three octets
        // followed by that data.
        "TLSA" => {
            let mut fields = value.split_whitespace();
            let mut octets = vec![
                fields.next()?.parse().ok()?,
                fields.next()?.parse().ok()?,
                fields.next()?.parse().ok()?,
            ];
            octets.extend(hex_octets(fields)?);
            RData::NULL(TLSA_TYPE_CODE, NULL::new(&octets).ok()?.into_owned())
        }
        // "<order> <preference> <flags> <service> <regexp> <replacement>", the three middle
        // fields character strings and the last a domain name (RFC 3403 §4.1).
        "NAPTR" => {
            let written = written_fields(value)?;
            let [order, preference, flags, services, regexp, replacement] = written.as_slice()
            else {
                return None;
            };
            RData::NAPTR(NAPTR {
                order: order.parse().ok()?,
                preference: preference.parse().ok()?,
                flags: CharacterString::new(flags.as_bytes()).ok()?.into_owned(),
                services: CharacterString::new(services.as_bytes()).ok()?.into_owned(),
                regexp: CharacterString::new(regexp.as_bytes()).ok()?.into_owned(),
                replacement: Name::new(replacement).ok()?.into_owned(),
            })
        }
        // A sender policy carries character strings, as the `TXT` type that replaced it does
        // (RFC 4408 §3.1.1), so its data is those strings' own octets.
        "SPF" => RData::NULL(
            SPF_TYPE_CODE,
            NULL::new(&character_string_octets(value)?).ok()?.into_owned(),
        ),
        // "<priority> <target> <key>=<value>…", one form for both service bindings
        // ([`service_binding`]).
        "SVCB" => RData::SVCB(service_binding(value)?),
        "HTTPS" => RData::HTTPS(HTTPS(service_binding(value)?)),
        _other => return None,
    };
    Some(data)
}

/// The OCTETS a hexadecimal field of a record value spells, read through the maintained `hex`
/// decoder — and `None` for a field that spells no octets at all.
///
/// A digest or a fingerprint is written as hexadecimal digits that may be laid out in groups, so
/// the groups are joined before they are read: what the field names is the one string of octets
/// they spell together.
fn hex_octets<'a>(fields: impl Iterator<Item = &'a str>) -> Option<Vec<u8>> {
    let digits: String = fields.collect();
    if digits.is_empty() {
        return None;
    }
    ::hex::decode(digits).ok()
}

/// The FIELDS one record value is written as: its whitespace-separated fields, with a field
/// enclosed in quotation marks read as the ONE field it spells however much whitespace it
/// carries, and a backslash taking the character after it as written.
///
/// The data of a type whose fields are themselves character strings is written this way — a
/// certification authority authorization's value and a naming authority pointer's flags, service
/// and replacement expression among them — so a value carrying a space inside one field is read as
/// the fields it has rather than split on that space. `None` for a value whose quotation is left
/// open, which spells no sequence of fields at all.
fn written_fields(value: &str) -> Option<Vec<String>> {
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut written = false;
    let mut quoted = false;
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            field.push(character);
            escaped = false;
            continue;
        }
        match character {
            '\\' => {
                escaped = true;
                written = true;
            }
            '"' => {
                quoted = !quoted;
                written = true;
            }
            _ if character.is_whitespace() && !quoted => {
                if written {
                    fields.push(::std::mem::take(&mut field));
                    written = false;
                }
            }
            _ => {
                field.push(character);
                written = true;
            }
        }
    }
    if quoted || escaped {
        return None;
    }
    if written {
        fields.push(field);
    }
    Some(fields)
}

/// The SERVICE BINDING one value spells: the priority a client reads the alternatives in, the
/// target the binding points at, and the parameters it carries ([`service_parameter`]).
///
/// "<SvcPriority> <TargetName> <SvcParams>" is the one form the two binding types are written in
/// (RFC 9460 §2.1), which is why both are read here. `None` for a value naming no priority or no
/// target, and for one carrying a parameter that is not of its key's own form.
fn service_binding(value: &str) -> Option<SVCB<'static>> {
    let written = written_fields(value)?;
    let (priority, target) = (written.first()?, written.get(1)?);
    let mut binding = SVCB::new(
        priority.parse().ok()?,
        Name::new(target).ok()?.into_owned(),
    );
    for parameter in written.iter().skip(2) {
        let (key, written) = match parameter.split_once('=') {
            Some((key, written)) => (key, Some(written)),
            None => (parameter.as_str(), None),
        };
        service_parameter(&mut binding, key, written)?;
    }
    Some(binding)
}

/// Carry the service parameter `key` spells, written as `written`, on `binding` — and `None` for
/// a value that is not of that key's own form.
///
/// Each key fixes the form of its value (RFC 9460 §7): a list of keys that must be understood, a
/// list of application protocols, no value at all, a port, a list of addresses of one family, and
/// an encrypted-client-hello configuration written in base 64. A key with no name of its own
/// carries its value's octets as written, which is how an unrecognised key travels (§2.1).
fn service_parameter(binding: &mut SVCB<'static>, key: &str, written: Option<&str>) -> Option<()> {
    match key {
        "mandatory" => {
            let keys: Option<Vec<u16>> = written?.split(',').map(service_parameter_key).collect();
            binding.set_mandatory(keys?.into_iter());
        }
        "alpn" => {
            let protocols: Option<Vec<CharacterString<'static>>> = written?
                .split(',')
                .map(|protocol| {
                    CharacterString::new(protocol.as_bytes())
                        .ok()
                        .map(CharacterString::into_owned)
                })
                .collect();
            binding.set_alpn(&protocols?);
        }
        "no-default-alpn" => {
            if written.is_some() {
                return None;
            }
            binding.set_no_default_alpn();
        }
        "port" => binding.set_port(written?.parse().ok()?),
        "ipv4hint" => {
            let addresses: Option<Vec<u32>> = written?
                .split(',')
                .map(|address| address.parse::<Ipv4Addr>().ok().map(u32::from))
                .collect();
            binding.set_ipv4hint(&addresses?);
        }
        "ipv6hint" => {
            let addresses: Option<Vec<u128>> = written?
                .split(',')
                .map(|address| address.parse::<Ipv6Addr>().ok().map(u128::from))
                .collect();
            binding.set_ipv6hint(&addresses?);
        }
        "ech" => {
            let configuration = ::aws_smithy_types::base64::decode(written?).ok()?;
            binding.set_param(SVCParam::Unknown(
                ECH_PARAMETER_KEY,
                Cow::Owned(configuration),
            ));
        }
        named => {
            let code = service_parameter_key(named)?;
            let octets = written.unwrap_or_default().as_bytes().to_vec();
            binding.set_param(SVCParam::Unknown(code, Cow::Owned(octets)));
        }
    }
    Some(())
}

/// The KEY NUMBER a service parameter is named by: the numbers the registry RFC 9460 §14.3.2
/// establishes for the named keys, and the number `keyNNNNN` spells for a key with no name of its
/// own (§2.1). `None` for a name that is neither.
fn service_parameter_key(name: &str) -> Option<u16> {
    match name.trim() {
        "mandatory" => Some(0),
        "alpn" => Some(1),
        "no-default-alpn" => Some(2),
        "port" => Some(3),
        "ipv4hint" => Some(4),
        "ech" => Some(ECH_PARAMETER_KEY),
        "ipv6hint" => Some(6),
        named => named.strip_prefix("key")?.parse().ok(),
    }
}

/// The key number of the encrypted-client-hello parameter, from that same registry: the one named
/// key whose value the crate carries as written ([`service_parameter`]).
const ECH_PARAMETER_KEY: u16 = 5;

/// The CHARACTER STRINGS one `TXT` value carries: a record set holds them quoted, which is how
/// the API takes and reports them, and a value may carry several beside one another ("a TXT
/// record contains one or more strings"), each of which is a string of its own on the wire.
///
/// A value carrying no quotes at all is the one string it spells. `None` for a value no `TXT`
/// record can carry — one whose strings are past the 255 octets a character string can hold.
fn text_strings(value: &str) -> Option<TXT<'static>> {
    let mut text = TXT::new();
    for string in character_strings(value)? {
        text = text.with_string(string).ok()?;
    }
    Some(text.into_owned())
}

/// The character strings `value` spells, each without the quotation marks it was written with, or
/// `None` for a value that is no sequence of quoted character strings.
///
/// One reading for both types whose data is character strings — `TXT` and the `SPF` it replaced —
/// so the two cannot carry different strings for the same value.
fn character_strings(value: &str) -> Option<Vec<&str>> {
    let mut strings: Vec<&str> = Vec::new();
    let mut rest = value.trim();
    if !rest.starts_with('"') {
        return Some(vec![rest]);
    }
    while let Some(after_quote) = rest.strip_prefix('"') {
        let (string, remainder) = after_quote.split_once('"')?;
        strings.push(string);
        rest = remainder.trim_start();
    }
    // Text after the last closing quote belongs to no string: the value is not the quoted form
    // it opened with, and nothing here reads it as one.
    rest.is_empty().then_some(strings)
}

/// The OCTETS a sequence of character strings travels as: each string preceded by the length
/// octet that bounds it (RFC 1035 §3.3), which is the data a record of a type whose form the
/// message crate does not carry holds them in ([`SPF_TYPE_CODE`]).
///
/// `None` for a value that is no sequence of character strings, and for one carrying a string
/// past the octets a length octet can bound.
fn character_string_octets(value: &str) -> Option<Vec<u8>> {
    let mut octets: Vec<u8> = Vec::new();
    for string in character_strings(value)? {
        let bytes = string.as_bytes();
        octets.push(u8::try_from(bytes.len()).ok()?);
        octets.extend_from_slice(bytes);
    }
    Some(octets)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: one value of a record set is carried in its own type's binary form, and a value
    /// that is not of its type carries no record at all.
    ///
    /// The rows span the types a zone's answers are carried in and the forms a value is written
    /// in: an address of each family, a name, a quoted text value, a text value carrying two
    /// strings beside one another, the multi-field forms, a hexadecimal field, the parameters of
    /// a service binding, and a value of the wrong form for its type.
    ///
    /// Source of the type set: `ResourceRecordSet$Type`'s own value set (the `RRType` enum), each
    /// value of which a record set may be written with.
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
            // One row per type the API's own value set declares beyond those, each written in the
            // form that type publishes its record data in.
            (
                "an authorization of the Amazon certification authority",
                "CAA",
                "0 issue \"amazon.com\"",
                true,
            ),
            ("one authorizing no issuer at all", "CAA", "0 issuewild \";\"", true),
            (
                "a critical report address",
                "CAA",
                "128 iodef \"mailto:security@example.com\"",
                true,
            ),
            ("a CAA value naming no value", "CAA", "0 issue", false),
            (
                "a CAA value whose flags are no octet",
                "CAA",
                "999 issue \"amazon.com\"",
                false,
            ),
            (
                "a delegation signer",
                "DS",
                "60485 13 1 2BB183AF5F22588179A53B0A98631FAD1A292118",
                true,
            ),
            (
                "a DS value whose digest is no hexadecimal",
                "DS",
                "60485 13 1 not-a-digest",
                false,
            ),
            (
                "a secure shell key fingerprint",
                "SSHFP",
                "4 1 DD465C09CFA51FB45020CC83316FFF21B9EC74AC",
                true,
            ),
            (
                "a TLS certificate association",
                "TLSA",
                "3 1 1 0B0B2F4A6B8C0D2E4F6A8B0C2D4E6F8A0C2E4F6A",
                true,
            ),
            (
                "a naming authority pointer",
                "NAPTR",
                "100 50 \"s\" \"z3950+I2L+I2C\" \"\" _z3950._tcp.example.com.",
                true,
            ),
            (
                "one carrying a rewrite expression with its own spaces",
                "NAPTR",
                "10 100 \"u\" \"E2U+sip\" \"!^.*$!sip:help desk@example.com!\" .",
                true,
            ),
            (
                "a NAPTR value naming no replacement",
                "NAPTR",
                "100 50 \"s\" \"z3950+I2L+I2C\" \"\"",
                false,
            ),
            ("a sender policy", "SPF", "\"v=spf1 include:amazonses.com ~all\"", true),
            ("a sender policy left open", "SPF", "\"v=spf1", false),
            (
                "a service binding and its parameters",
                "SVCB",
                "1 svc.example.net. alpn=\"h3,h2\" port=8443 ipv4hint=192.0.2.1,192.0.2.2",
                true,
            ),
            ("a service binding in its alias form", "SVCB", "0 svc.example.net.", true),
            (
                "an HTTPS binding at the owner name",
                "HTTPS",
                "1 . alpn=h2 no-default-alpn ipv6hint=2001:db8::1",
                true,
            ),
            (
                "one carrying a parameter named by its key number",
                "HTTPS",
                "1 . key65280=anything",
                true,
            ),
            ("a binding whose port is no number", "HTTPS", "1 . port=https", false),
            ("a binding naming no target", "SVCB", "1", false),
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
            ("an authorization question", QTYPE::TYPE(TYPE::CAA), Some("CAA")),
            ("a delegation signer question", QTYPE::TYPE(TYPE::DS), Some("DS")),
            ("a naming authority question", QTYPE::TYPE(TYPE::NAPTR), Some("NAPTR")),
            ("a service binding question", QTYPE::TYPE(TYPE::SVCB), Some("SVCB")),
            ("an HTTPS binding question", QTYPE::TYPE(TYPE::HTTPS), Some("HTTPS")),
            // The three types a question names by their own code ([`SSHFP_TYPE_CODE`]).
            (
                "a key fingerprint question",
                QTYPE::TYPE(TYPE::Unknown(SSHFP_TYPE_CODE)),
                Some("SSHFP"),
            ),
            (
                "a TLS association question",
                QTYPE::TYPE(TYPE::Unknown(TLSA_TYPE_CODE)),
                Some("TLSA"),
            ),
            (
                "a sender policy question",
                QTYPE::TYPE(TYPE::Unknown(SPF_TYPE_CODE)),
                Some("SPF"),
            ),
            (
                "a question about a type no record set carries",
                QTYPE::TYPE(TYPE::HINFO),
                None,
            ),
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
