// SPDX-License-Identifier: CC0-1.0

//! The certificate a PEER presented in a handshake, read into the FIELDS a program of this
//! runtime reads off it.
//!
//! A client that verifies the host it dialled does it on the parsed form of the peer's
//! certificate: the standard library's TLS layer answers `getpeercert()` with the
//! certificate's own fields — its subject and issuer names, its version, its serial number,
//! the window it is valid over and the alternative names it covers — and a client library
//! then matches the name it dialled against those names itself (RFC 6125). So the parsed form
//! is part of what a negotiated session REPORTS, and this module is the reading of it.
//!
//! Nothing is invented here: every value is read out of the DER the handshake received, by the
//! X.509 parser this tree already parses certificates with. A certificate that does not parse
//! reports no fields at all, which is what a reader with nothing to read reports.

use ::serde_json::{json, Value};
use ::x509_cert::der::asn1::{Ia5StringRef, PrintableStringRef, TeletexStringRef, Utf8StringRef};
use ::x509_cert::der::oid::AssociatedOid as _;
use ::x509_cert::der::{DateTime, Decode as _};
use ::x509_cert::ext::pkix::name::GeneralName;
use ::x509_cert::ext::pkix::SubjectAltName;
use ::x509_cert::name::Name;
use ::x509_cert::Certificate as X509Certificate;

/// The attribute types a distinguished name is written with, each under the descriptor it is
/// reported by: the descriptors RFC 4519 §2 states for the attribute types of a name, and the
/// `emailAddress` of RFC 5280 §A.1. An attribute type outside this table is reported by its
/// own object identifier in dotted form, which is what a reader holding no descriptor for it
/// reports.
const ATTRIBUTE_DESCRIPTORS: &[(&str, &str)] = &[
    ("2.5.4.3", "commonName"),
    ("2.5.4.4", "surname"),
    ("2.5.4.5", "serialNumber"),
    ("2.5.4.6", "countryName"),
    ("2.5.4.7", "localityName"),
    ("2.5.4.8", "stateOrProvinceName"),
    ("2.5.4.9", "streetAddress"),
    ("2.5.4.10", "organizationName"),
    ("2.5.4.11", "organizationalUnitName"),
    ("2.5.4.12", "title"),
    ("2.5.4.42", "givenName"),
    ("0.9.2342.19200300.100.1.1", "userId"),
    ("0.9.2342.19200300.100.1.25", "domainComponent"),
    ("1.2.840.113549.1.9.1", "emailAddress"),
];

/// The months of the year as a certificate TIME names them: the three-letter abbreviations an
/// X.509 time is written with, January first.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The fields the certificate in `der` carries, as a program of this runtime reads them off a
/// negotiated session: the subject and the issuer name, the version, the serial number, the
/// validity window and the alternative names the certificate covers.
///
/// `None` for bytes that are no certificate, which is a peer certificate with nothing to read.
#[must_use]
pub fn fields_of(der: &[u8]) -> Option<Value> {
    let certificate = X509Certificate::from_der(der).ok()?;
    let fields = &certificate.tbs_certificate;
    let mut read = ::serde_json::Map::new();
    read.insert("subject".to_string(), distinguished_name(&fields.subject));
    read.insert("issuer".to_string(), distinguished_name(&fields.issuer));
    // The VERSION as the standard numbers it: the encoded value is one less than the version
    // it names (RFC 5280 §4.1.2.1), so a `v3` certificate reports 3.
    read.insert("version".to_string(), json!(version_of(fields.version)));
    read.insert(
        "serialNumber".to_string(),
        json!(serial_number(fields.serial_number.as_bytes())),
    );
    if let Some(stated) = certificate_time(&fields.validity.not_before) {
        read.insert("notBefore".to_string(), json!(stated));
    }
    if let Some(stated) = certificate_time(&fields.validity.not_after) {
        read.insert("notAfter".to_string(), json!(stated));
    }
    let covered = alternative_names(&certificate);
    if !covered.is_empty() {
        read.insert("subjectAltName".to_string(), json!(covered));
    }
    Some(Value::Object(read))
}

/// One X.509 `Name` as it is reported: each of its relative distinguished names in the order
/// the certificate's DER carries them, and inside each the attribute types it holds, as
/// `[descriptor, value]` pairs.
fn distinguished_name(name: &Name) -> Value {
    let read: Vec<Value> = name
        .0
        .iter()
        .map(|relative| {
            let pairs: Vec<Value> = relative
                .0
                .iter()
                .filter_map(|attribute| {
                    let value = attribute_value(attribute)?;
                    Some(json!([descriptor_of(&attribute.oid.to_string()), value]))
                })
                .collect();
            Value::Array(pairs)
        })
        .collect();
    Value::Array(read)
}

/// The version number a certificate's encoded version names (RFC 5280 §4.1.2.1).
fn version_of(version: ::x509_cert::certificate::Version) -> u8 {
    match version {
        ::x509_cert::certificate::Version::V1 => 1,
        ::x509_cert::certificate::Version::V2 => 2,
        ::x509_cert::certificate::Version::V3 => 3,
    }
}

/// The descriptor one attribute type is reported by: the one [`ATTRIBUTE_DESCRIPTORS`] states
/// for it, and the object identifier itself for a type the table holds none for.
fn descriptor_of(oid: &str) -> String {
    ATTRIBUTE_DESCRIPTORS
        .iter()
        .find(|(stated, _)| *stated == oid)
        .map_or_else(|| oid.to_string(), |(_, descriptor)| (*descriptor).to_string())
}

/// One attribute of a name as text, whichever of the ASN.1 string types X.509 allows for it
/// the certificate used; `None` when the attribute is not a string at all.
fn attribute_value(attribute: &::x509_cert::attr::AttributeTypeAndValue) -> Option<String> {
    if let Ok(value) = attribute.value.decode_as::<Utf8StringRef<'_>>() {
        return Some(value.as_str().to_string());
    }
    if let Ok(value) = attribute.value.decode_as::<PrintableStringRef<'_>>() {
        return Some(value.as_str().to_string());
    }
    if let Ok(value) = attribute.value.decode_as::<Ia5StringRef<'_>>() {
        return Some(value.as_str().to_string());
    }
    attribute
        .value
        .decode_as::<TeletexStringRef<'_>>()
        .ok()
        .map(|value| value.as_str().to_string())
}

/// The alternative names the certificate covers, each as the `[kind, name]` pair it is
/// reported as — the kinds a client matches a host against among them.
fn alternative_names(certificate: &X509Certificate) -> Vec<Value> {
    let Some(extension) = certificate
        .tbs_certificate
        .extensions
        .as_ref()
        .and_then(|extensions| {
            extensions
                .iter()
                .find(|extension| extension.extn_id == SubjectAltName::OID)
        })
    else {
        return Vec::new();
    };
    let Ok(names) = SubjectAltName::from_der(extension.extn_value.as_bytes()) else {
        return Vec::new();
    };
    names
        .0
        .iter()
        .filter_map(|name| match name {
            GeneralName::DnsName(dns) => Some(json!(["DNS", dns.as_str()])),
            GeneralName::Rfc822Name(email) => Some(json!(["email", email.as_str()])),
            GeneralName::UniformResourceIdentifier(uri) => Some(json!(["URI", uri.as_str()])),
            GeneralName::IpAddress(address) => Some(json!(["IP Address", written(address)?])),
            _ => None,
        })
        .collect()
}

/// An address an alternative name carries, written the way a host writes one: four octets as
/// an IPv4 address, sixteen as an IPv6 one, and `None` for a length that is neither.
fn written(address: &::x509_cert::der::asn1::OctetString) -> Option<String> {
    let octets = address.as_bytes();
    if let Ok(four) = <[u8; 4]>::try_from(octets) {
        return Some(::std::net::Ipv4Addr::from(four).to_string());
    }
    let sixteen = <[u8; 16]>::try_from(octets).ok()?;
    Some(::std::net::Ipv6Addr::from(sixteen).to_string())
}

/// One bound of a validity window in the format a certificate TIME is reported in:
/// `"Mon DD HH:MM:SS YYYY GMT"`, the day right-aligned in two columns as an X.509 time is
/// printed.
///
/// `None` for an instant outside the range the parser represents, which is reported as a bound
/// that could not be read.
fn certificate_time(time: &::x509_cert::time::Time) -> Option<String> {
    let stated = DateTime::from_unix_duration(time.to_unix_duration()).ok()?;
    let month = MONTHS.get(usize::from(stated.month()).checked_sub(1)?)?;
    Some(format!(
        "{month} {day:>2} {hour:02}:{minute:02}:{second:02} {year} GMT",
        day = stated.day(),
        hour = stated.hour(),
        minute = stated.minutes(),
        second = stated.seconds(),
        year = stated.year(),
    ))
}

/// Bytes as the upper-case hexadecimal a serial number is reported in.
///
/// What is reported is the integer's MAGNITUDE: an integer is encoded in as few octets as
/// carry it, with a leading zero octet ONLY where the next octet's high bit is set and would
/// otherwise read as a negative number (X.690 §8.3.2), so that padding octet is not part of
/// the number a reader of the serial sees.
fn serial_number(bytes: &[u8]) -> String {
    let magnitude = match bytes {
        [0x00, carried @ ..] if !carried.is_empty() => carried,
        whole => whole,
    };
    ::hex::encode_upper(magnitude)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real certificate for `names`, minted by the generator this tree mints certificates
    /// with — so what is read below is a certificate's own DER rather than bytes written here.
    fn certificate(names: &[&str]) -> Vec<u8> {
        let key = ::rcgen::KeyPair::generate().expect("a key pair");
        let mut params = ::rcgen::CertificateParams::new(
            names.iter().map(|name| (*name).to_string()).collect::<Vec<_>>(),
        )
        .expect("certificate parameters");
        let mut subject = ::rcgen::DistinguishedName::new();
        subject.push(::rcgen::DnType::CommonName, names[0]);
        subject.push(::rcgen::DnType::OrganizationName, "an emulator");
        params.distinguished_name = subject;
        params
            .self_signed(&key)
            .expect("a self-signed certificate")
            .der()
            .to_vec()
    }

    /// RULE: the fields reported for a peer certificate are the certificate's own — its
    /// subject, its issuer, its version, its serial number, its validity window and every
    /// alternative name it covers.
    ///
    /// The rows differ along what the rule generalises over: how many and which KINDS of
    /// alternative name a certificate carries (one host name, several, a name beside an IPv4
    /// address, a name beside the IPv6 loopback).
    #[test]
    fn the_fields_reported_are_the_certificates_own() {
        let rows: &[(&str, &[&str], &[&str])] = &[
            (
                "one host name",
                &["dynamodb.us-east-1.amazonaws.com"],
                &["DNS:dynamodb.us-east-1.amazonaws.com"],
            ),
            (
                "several host names",
                &["sts.amazonaws.com", "sts.us-west-2.amazonaws.com"],
                &["DNS:sts.amazonaws.com", "DNS:sts.us-west-2.amazonaws.com"],
            ),
            (
                "a name beside an address",
                &["localhost", "127.0.0.1"],
                &["DNS:localhost", "IP Address:127.0.0.1"],
            ),
            (
                "a name beside the IPv6 loopback",
                &["localhost", "::1"],
                &["DNS:localhost", "IP Address:::1"],
            ),
        ];
        for (case, names, expected) in rows {
            let der = certificate(names);
            let read = fields_of(&der)
                .unwrap_or_else(|| panic!("case {case:?}: the certificate must be read"));
            assert_eq!(
                read["version"],
                json!(3),
                "case {case:?}: expected version 3, got {read}"
            );
            let subject = read["subject"].clone();
            assert_eq!(
                subject,
                json!([
                    [["commonName", names[0]]],
                    [["organizationName", "an emulator"]]
                ]),
                "case {case:?}: expected the certificate's own subject, got {subject}"
            );
            assert_eq!(
                read["issuer"], subject,
                "case {case:?}: a self-signed certificate is its own issuer, got {read}"
            );
            let serial = read["serialNumber"].as_str().unwrap_or_default();
            assert!(
                !serial.is_empty() && serial.chars().all(|digit| digit.is_ascii_hexdigit()),
                "case {case:?}: expected the serial number in hexadecimal, got {serial:?}"
            );
            for bound in ["notBefore", "notAfter"] {
                let stated = read[bound].as_str().unwrap_or_default();
                assert!(
                    MONTHS.iter().any(|month| stated.starts_with(month))
                        && stated.ends_with(" GMT"),
                    "case {case:?}: expected {bound} as a certificate time, got {stated:?}"
                );
            }
            let covered: Vec<String> = read["subjectAltName"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|entry| {
                    format!(
                        "{}:{}",
                        entry[0].as_str().unwrap_or_default(),
                        entry[1].as_str().unwrap_or_default()
                    )
                })
                .collect();
            assert_eq!(
                covered,
                expected.iter().map(|one| (*one).to_string()).collect::<Vec<_>>(),
                "case {case:?}: expected the names the certificate covers, got {covered:?}"
            );
        }
    }

    /// RULE: a serial number is reported as the hexadecimal of the integer's magnitude, so the
    /// octet an encoder pads a high-bit value with is not part of what a reader sees.
    ///
    /// The rows differ along what the rule generalises over: a one-octet value, a value whose
    /// high bit is set and so carries the padding octet, a value whose high bit is clear and
    /// carries none, the zero integer, and a long value.
    #[test]
    fn a_serial_number_is_the_magnitude_in_hexadecimal() {
        let rows: &[(&str, &[u8], &str)] = &[
            ("one octet", &[0x01], "01"),
            ("a padded high-bit value", &[0x00, 0xAB, 0xCD], "ABCD"),
            ("an unpadded value", &[0x7F, 0x0E], "7F0E"),
            ("the zero integer", &[0x00], "00"),
            (
                "a long value",
                &[0x00, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10],
                "FEDCBA9876543210",
            ),
        ];
        for (case, bytes, expected) in rows {
            let actual = serial_number(bytes);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// RULE: bytes that are no certificate report no fields.
    #[test]
    fn bytes_that_are_no_certificate_report_nothing() {
        for (case, bytes) in [
            ("no bytes at all", Vec::new()),
            ("bytes of something else", b"not a certificate".to_vec()),
            ("a truncated certificate", certificate(&["localhost"])[..20].to_vec()),
        ] {
            assert!(
                fields_of(&bytes).is_none(),
                "case {case:?}: expected no fields to be read"
            );
        }
    }
}
