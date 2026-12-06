// SPDX-License-Identifier: CC0-1.0

//! The extensions the certification request a private CA publishes ASKS FOR.
//!
//! The rule under test: `CertificateAuthorityConfiguration$CsrExtensions` "Describes the
//! certificate extensions to be added to the certificate signing request (CSR)", and
//! `KeyUsage` "Defines one or more purposes for which the key contained in the certificate
//! can be used. Default value for each option is false" — so the PKCS#10 request
//! `GetCertificateAuthorityCsr` hands out carries, among the extensions it asks for (RFC
//! 2985 section 5.4.2), a `keyUsage` extension (RFC 5280 section 4.2.1.3) asserting EXACTLY
//! the bits the configuration set true and no others. A configuration that asks for no key
//! usage asks for no such extension.
//!
//! The rows span what the rule generalises over: which of the nine bits are set — each one
//! alone, the three the issue cited, all nine at once, the two whose bits sit in the second
//! octet of the bit string, and none at all — plus the configurations that name no key usage
//! and no `CsrExtensions` at all.
//!
//! The nine bits are the members of `smithy_query(query="shape",shape="KeyUsage")`, in the
//! order that shape declares them, which is the order RFC 5280 section 4.2.1.3 numbers the
//! named bits of the extension in.
//!
//! The same rule holds for the configuration's OTHER member: `SubjectInformationAccess`
//! "provides a path to additional information pertaining to the CA, such as revocation and
//! policy", so the request asks for a `subjectInfoAccess` extension (RFC 5280 section
//! 4.2.2.2) holding exactly the access descriptions the configuration lists, in the order it
//! lists them, each naming the access method the description states and the general name it
//! is reached at — and a configuration listing none asks for no such extension. The second
//! test below drives that over every `AccessMethodType` the model publishes, a method stating
//! a custom object identifier, every `GeneralName` option a location may take, and the
//! configurations that list nothing.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use x509_cert::der::oid::AssociatedOid;
use x509_cert::der::{Decode, Encode};
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{KeyUsage, KeyUsages, SubjectInfoAccessSyntax};
use x509_cert::ext::{Extension, Extensions};

use crate::private_ca_lifecycle::{request_of, string, subject_common_name, Emulator};

/// The attribute a PKCS#10 request states the extensions it asks for in: `pkcs-9-at-
/// extensionRequest` (RFC 2985 section 5.4.2).
const EXTENSION_REQUEST: &str = "1.2.840.113549.1.9.14";

/// How long a poll for a due transition may take before the suite gives up.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Every member of `KeyUsage`, with the named bit of the extension it sets.
const BITS: &[(&str, KeyUsages)] = &[
    ("DigitalSignature", KeyUsages::DigitalSignature),
    ("NonRepudiation", KeyUsages::NonRepudiation),
    ("KeyEncipherment", KeyUsages::KeyEncipherment),
    ("DataEncipherment", KeyUsages::DataEncipherment),
    ("KeyAgreement", KeyUsages::KeyAgreement),
    ("KeyCertSign", KeyUsages::KeyCertSign),
    ("CRLSign", KeyUsages::CRLSign),
    ("EncipherOnly", KeyUsages::EncipherOnly),
    ("DecipherOnly", KeyUsages::DecipherOnly),
];

/// One configuration, and the key usage the request it produces must ask for.
struct Row {
    /// The case every assertion of the row names.
    case: String,
    /// The `CsrExtensions` the CA is created with, when the row names any.
    csr_extensions: Option<Value>,
    /// The members the request's `keyUsage` extension must assert, or none when the request
    /// must carry no such extension.
    asserted: Option<Vec<&'static str>>,
}

/// A `CsrExtensions` value asking for the `KeyUsage` members `members` names.
fn key_usage_configuration(members: &[&str]) -> Value {
    let mut usage = serde_json::Map::new();
    for member in members {
        usage.insert((*member).to_string(), json!(true));
    }
    json!({"KeyUsage": Value::Object(usage)})
}

/// Every row this suite drives.
fn rows() -> Vec<Row> {
    // One row per member: a configuration asking for that bit alone.
    let mut rows: Vec<Row> = BITS
        .iter()
        .map(|(member, _)| Row {
            case: format!("{member} alone"),
            csr_extensions: Some(key_usage_configuration(&[member])),
            asserted: Some(vec![member]),
        })
        .collect();
    let every: Vec<&'static str> = BITS.iter().map(|(member, _)| *member).collect();
    rows.push(Row {
        case: "the three a CA certificate is usually asked for".to_string(),
        csr_extensions: Some(key_usage_configuration(&[
            "DigitalSignature",
            "KeyCertSign",
            "CRLSign",
        ])),
        asserted: Some(vec!["DigitalSignature", "KeyCertSign", "CRLSign"]),
    });
    rows.push(Row {
        case: "every member at once".to_string(),
        csr_extensions: Some(key_usage_configuration(&every)),
        asserted: Some(every.clone()),
    });
    rows.push(Row {
        case: "the two bits of the second octet".to_string(),
        csr_extensions: Some(key_usage_configuration(&["EncipherOnly", "DecipherOnly"])),
        asserted: Some(vec!["EncipherOnly", "DecipherOnly"]),
    });
    rows.push(Row {
        case: "a key usage with every member false".to_string(),
        csr_extensions: Some(key_usage_configuration(&[])),
        asserted: None,
    });
    rows.push(Row {
        case: "CsrExtensions naming no key usage".to_string(),
        csr_extensions: Some(json!({})),
        asserted: None,
    });
    rows.push(Row {
        case: "no CsrExtensions at all".to_string(),
        csr_extensions: None,
        asserted: None,
    });
    rows
}

/// A `CreateCertificateAuthority` body for one row.
fn create_request(row: &Row, common_name: &str) -> Value {
    let mut configuration = json!({
        "KeyAlgorithm": "RSA_2048",
        "SigningAlgorithm": "SHA256WITHRSA",
        "Subject": {"CommonName": common_name},
    });
    if let Some(csr_extensions) = &row.csr_extensions {
        configuration["CsrExtensions"] = csr_extensions.clone();
    }
    json!({
        "CertificateAuthorityConfiguration": configuration,
        "CertificateAuthorityType": "ROOT",
    })
}

/// Poll `DescribeCertificateAuthority` until the CA reports `status`: a new CA settles on
/// the clock, so the suite looks again until the condition holds.
async fn poll_for_status(emulator: &Emulator, case: &str, arn: &str, status: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = emulator
            .ok(case, "DescribeCertificateAuthority", &json!({"CertificateAuthorityArn": arn}))
            .await;
        let reported = string(&described["CertificateAuthority"], "Status", case);
        if reported == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the CA to report {status:?}, it still reports {reported:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The extensions the certification request `csr` asks for: the ones its `extensionRequest`
/// attribute (RFC 2985 section 5.4.2) holds, whichever member of the configuration asked for
/// them.
fn requested_extensions(csr: &str, case: &str) -> Vec<Extension> {
    let request = request_of(csr, case);
    request
        .info
        .attributes
        .iter()
        .filter(|attribute| attribute.oid.to_string() == EXTENSION_REQUEST)
        .flat_map(|attribute| attribute.values.iter())
        .flat_map(|value| {
            let der = value.to_der().expect("an attribute value re-encodes");
            Extensions::from_der(&der).unwrap_or_else(|error| {
                panic!("case {case:?}: the requested extensions are a SEQUENCE: {error}")
            })
        })
        .collect()
}

/// The `keyUsage` extension the certification request `csr` asks for, when it asks for one.
fn requested_key_usage(csr: &str, case: &str) -> Option<KeyUsage> {
    let extensions = requested_extensions(csr, case);
    let extension = extensions
        .iter()
        .find(|extension| extension.extn_id == KeyUsage::OID)?;
    assert!(
        extension.critical,
        "case {case:?}: a requested keyUsage is marked critical (RFC 5280 section 4.2.1.3)"
    );
    Some(
        KeyUsage::from_der(extension.extn_value.as_bytes()).unwrap_or_else(|error| {
            panic!("case {case:?}: the keyUsage extension is a BIT STRING: {error}")
        }),
    )
}

/// The request a CA publishes asks for the key usage its configuration named, bit for bit.
#[tokio::test]
async fn a_published_request_asks_for_the_key_usage_its_configuration_names() {
    let emulator = Emulator::new();
    let rows = rows();

    // Create every CA first, then poll: the certification request is a product of creation
    // and is published once creation has settled.
    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                &row.case,
                "CreateCertificateAuthority",
                &create_request(row, &format!("csr-extensions-{index}")),
            )
            .await;
        authorities.push(string(&created, "CertificateAuthorityArn", &row.case));
    }
    for (row, arn) in rows.iter().zip(&authorities) {
        poll_for_status(&emulator, &row.case, arn, "PENDING_CERTIFICATE").await;
    }

    for (row, arn) in rows.iter().zip(&authorities) {
        let case = row.case.as_str();
        let csr = string(
            &emulator
                .ok(
                    case,
                    "GetCertificateAuthorityCsr",
                    &json!({"CertificateAuthorityArn": arn}),
                )
                .await,
            "Csr",
            case,
        );
        let usage = requested_key_usage(&csr, case);
        let Some(asserted) = &row.asserted else {
            assert!(
                usage.is_none(),
                "case {case:?}: a configuration asking for no key usage must ask for no \
                 keyUsage extension, got {usage:?}"
            );
            continue;
        };
        let usage = usage.unwrap_or_else(|| {
            panic!("case {case:?}: the published request must ask for a keyUsage extension")
        });
        // Exactly the configured bits: every member the row names is asserted, and every
        // member it does not name is clear.
        for (member, bit) in BITS {
            let expected = asserted.contains(member);
            assert_eq!(
                usage.0.contains(*bit),
                expected,
                "case {case:?}: expected {member} to be {expected}, got {usage:?}"
            );
        }
    }
}

/// Every member of `AccessMethodType`
/// (`smithy_query(query="shape",shape="AccessMethod")`), with the `id-ad` access method it
/// names: `id-ad-caRepository` (RFC 5280 section 4.2.2.2), `id-ad-rpkiManifest` (RFC 6487
/// section 4.8.8.1) and `id-ad-rpkiNotify` (RFC 8182 section 3.2).
const ACCESS_METHOD_TYPES: &[(&str, &str)] = &[
    ("CA_REPOSITORY", "1.3.6.1.5.5.7.48.5"),
    ("RESOURCE_PKI_MANIFEST", "1.3.6.1.5.5.7.48.10"),
    ("RESOURCE_PKI_NOTIFY", "1.3.6.1.5.5.7.48.13"),
];

/// An object identifier a method may name itself instead of a published type
/// (`AccessMethod$CustomObjectIdentifier`), spelled as that member's pattern admits.
const CUSTOM_ACCESS_METHOD: &str = "1.3.6.1.4.1.44947.2.1";

/// The extension a certification request asks a path to CA information in:
/// `id-pe-subjectInfoAccess` (RFC 5280 section 4.2.2.2).
const SUBJECT_INFO_ACCESS: &str = "1.3.6.1.5.5.7.1.11";

/// What one access description says the information is reached BY.
#[derive(Debug, Clone)]
enum Method {
    /// A published `AccessMethodType`.
    Named(&'static str),
    /// An object identifier the method states itself.
    Custom(&'static str),
}

impl Method {
    /// The `AccessMethod` a request states this method with.
    fn body(&self) -> Value {
        match self {
            Self::Named(name) => json!({"AccessMethodType": name}),
            Self::Custom(identifier) => json!({"CustomObjectIdentifier": identifier}),
        }
    }

    /// The object identifier the encoded description must name.
    fn oid(&self) -> String {
        match self {
            Self::Named(name) => ACCESS_METHOD_TYPES
                .iter()
                .find(|(published, _)| published == name)
                .map(|(_, oid)| (*oid).to_string())
                .unwrap_or_else(|| panic!("{name} is a published AccessMethodType")),
            Self::Custom(identifier) => (*identifier).to_string(),
        }
    }
}

/// Where one access description says the information is reached AT, as the option of
/// `GeneralName` it states (`smithy_query(query="shape",shape="GeneralName")`).
#[derive(Debug, Clone)]
enum Location {
    Uri(String),
    Dns(String),
    Mail(String),
    Ip(String),
    RegisteredId(String),
    /// A directory name, named here by the common name it carries.
    DirectoryCommonName(String),
}

impl Location {
    /// The `GeneralName` a request states this location with.
    fn body(&self) -> Value {
        match self {
            Self::Uri(value) => json!({"UniformResourceIdentifier": value}),
            Self::Dns(value) => json!({"DnsName": value}),
            Self::Mail(value) => json!({"Rfc822Name": value}),
            Self::Ip(value) => json!({"IpAddress": value}),
            Self::RegisteredId(value) => json!({"RegisteredId": value}),
            Self::DirectoryCommonName(value) => json!({"DirectoryName": {"CommonName": value}}),
        }
    }
}

/// One `CsrExtensions`, and the access descriptions the request it produces must ask for.
struct AccessRow {
    /// The case every assertion of the row names.
    case: String,
    /// The `CsrExtensions` the CA is created with.
    csr_extensions: Value,
    /// The descriptions the request's `subjectInfoAccess` extension must hold, in order, or
    /// none when the request must carry no such extension.
    described: Option<Vec<(Method, Location)>>,
    /// Whether the request must ALSO ask for a `keyUsage` extension: one member of the
    /// configuration reaching the request never costs the other its place.
    key_usage: bool,
}

/// A `CsrExtensions` value asking for the access descriptions `described` lists.
fn access_configuration(described: &[(Method, Location)]) -> Value {
    json!({
        "SubjectInformationAccess": described
            .iter()
            .map(|(method, location)| json!({
                "AccessMethod": method.body(),
                "AccessLocation": location.body(),
            }))
            .collect::<Vec<Value>>(),
    })
}

/// Every row the subject-information-access test drives.
fn access_rows() -> Vec<AccessRow> {
    // One row per published access method type, each reached at a URI.
    let mut rows: Vec<AccessRow> = ACCESS_METHOD_TYPES
        .iter()
        .map(|(named, _)| {
            let described = vec![(
                Method::Named(named),
                Location::Uri(format!("http://example.test/{}", named.to_lowercase())),
            )];
            AccessRow {
                case: format!("{named} at a URI"),
                csr_extensions: access_configuration(&described),
                described: Some(described),
                key_usage: false,
            }
        })
        .collect();
    let custom = vec![(
        Method::Custom(CUSTOM_ACCESS_METHOD),
        Location::Uri("http://example.test/custom".to_string()),
    )];
    rows.push(AccessRow {
        case: "a method stating its own object identifier".to_string(),
        csr_extensions: access_configuration(&custom),
        described: Some(custom),
        key_usage: false,
    });
    // Every other option a location may take, listed together: the extension holds them in
    // the order the configuration lists them.
    let locations = vec![
        (
            Method::Named("CA_REPOSITORY"),
            Location::Dns("repository.example.test".to_string()),
        ),
        (
            Method::Named("CA_REPOSITORY"),
            Location::Mail("ca@example.test".to_string()),
        ),
        (
            Method::Named("CA_REPOSITORY"),
            Location::Ip("198.51.100.7".to_string()),
        ),
        (
            Method::Named("CA_REPOSITORY"),
            Location::Ip("2001:db8::7".to_string()),
        ),
        (
            Method::Named("CA_REPOSITORY"),
            Location::RegisteredId("1.3.6.1.4.1.44947.2.9".to_string()),
        ),
        (
            Method::Named("CA_REPOSITORY"),
            Location::DirectoryCommonName("repository".to_string()),
        ),
    ];
    rows.push(AccessRow {
        case: "every other option a location may take".to_string(),
        csr_extensions: access_configuration(&locations),
        described: Some(locations),
        key_usage: false,
    });
    // Both members of the configuration at once.
    let beside_key_usage = vec![(
        Method::Named("CA_REPOSITORY"),
        Location::Uri("http://example.test/ca".to_string()),
    )];
    let mut configuration = access_configuration(&beside_key_usage);
    configuration["KeyUsage"] = json!({"KeyCertSign": true, "CRLSign": true});
    rows.push(AccessRow {
        case: "beside a key usage".to_string(),
        csr_extensions: configuration,
        described: Some(beside_key_usage),
        key_usage: true,
    });
    rows.push(AccessRow {
        case: "an empty subject information access".to_string(),
        csr_extensions: access_configuration(&[]),
        described: None,
        key_usage: false,
    });
    rows.push(AccessRow {
        case: "CsrExtensions naming no subject information access".to_string(),
        csr_extensions: json!({"KeyUsage": {"KeyCertSign": true}}),
        described: None,
        key_usage: true,
    });
    rows
}

/// A `CreateCertificateAuthority` body for one access row.
///
/// The key pair is an EC one: which extensions a request ASKS FOR does not depend on the key
/// it is made over, and an EC pair is the cheapest one to mint.
fn access_create_request(row: &AccessRow, common_name: &str) -> Value {
    json!({
        "CertificateAuthorityConfiguration": {
            "KeyAlgorithm": "EC_prime256v1",
            "SigningAlgorithm": "SHA256WITHECDSA",
            "Subject": {"CommonName": common_name},
            "CsrExtensions": row.csr_extensions.clone(),
        },
        "CertificateAuthorityType": "ROOT",
    })
}

/// The `subjectInfoAccess` extension the certification request `csr` asks for, when it asks
/// for one.
fn requested_subject_information_access(csr: &str, case: &str) -> Option<SubjectInfoAccessSyntax> {
    let extensions = requested_extensions(csr, case);
    let extension = extensions
        .iter()
        .find(|extension| extension.extn_id.to_string() == SUBJECT_INFO_ACCESS)?;
    assert!(
        !extension.critical,
        "case {case:?}: a requested subjectInfoAccess is non-critical (RFC 5280 section \
         4.2.2.2), got critical"
    );
    Some(
        SubjectInfoAccessSyntax::from_der(extension.extn_value.as_bytes()).unwrap_or_else(
            |error| panic!("case {case:?}: subjectInfoAccess is a SEQUENCE OF: {error}"),
        ),
    )
}

/// The encoded location `encoded` states is the one `expected` names.
fn assert_location(case: &str, index: usize, encoded: &GeneralName, expected: &Location) {
    match (expected, encoded) {
        (Location::Uri(value), GeneralName::UniformResourceIdentifier(encoded)) => assert_eq!(
            encoded.as_str(),
            value,
            "case {case:?}: description {index} expected the URI {value:?}, got {encoded:?}"
        ),
        (Location::Dns(value), GeneralName::DnsName(encoded)) => assert_eq!(
            encoded.as_str(),
            value,
            "case {case:?}: description {index} expected the DNS name {value:?}, got {encoded:?}"
        ),
        (Location::Mail(value), GeneralName::Rfc822Name(encoded)) => assert_eq!(
            encoded.as_str(),
            value,
            "case {case:?}: description {index} expected the mail name {value:?}, got {encoded:?}"
        ),
        (Location::Ip(value), GeneralName::IpAddress(encoded)) => {
            // RFC 5280 section 4.2.1.6 has the `iPAddress` option carry the address octets.
            let octets = match value.parse::<std::net::IpAddr>().expect("a row names an address")
            {
                std::net::IpAddr::V4(address) => address.octets().to_vec(),
                std::net::IpAddr::V6(address) => address.octets().to_vec(),
            };
            assert_eq!(
                encoded.as_bytes(),
                octets.as_slice(),
                "case {case:?}: description {index} expected the address {value:?}, got \
                 {encoded:?}"
            );
        }
        (Location::RegisteredId(value), GeneralName::RegisteredId(encoded)) => assert_eq!(
            &encoded.to_string(),
            value,
            "case {case:?}: description {index} expected the registered id {value:?}, got \
             {encoded:?}"
        ),
        (Location::DirectoryCommonName(value), GeneralName::DirectoryName(encoded)) => assert_eq!(
            &subject_common_name(encoded),
            value,
            "case {case:?}: description {index} expected the directory name {value:?}, got \
             {encoded:?}"
        ),
        (expected, encoded) => panic!(
            "case {case:?}: description {index} expected the location {expected:?}, got \
             {encoded:?}"
        ),
    }
}

/// The request a CA publishes asks for the subject information access its configuration
/// names, description for description.
#[tokio::test]
async fn a_published_request_asks_for_the_subject_information_access_its_configuration_names() {
    let emulator = Emulator::new();
    let rows = access_rows();

    // Create every CA first, then poll: the certification request is a product of creation
    // and is published once creation has settled.
    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                &row.case,
                "CreateCertificateAuthority",
                &access_create_request(row, &format!("csr-access-{index}")),
            )
            .await;
        authorities.push(string(&created, "CertificateAuthorityArn", &row.case));
    }
    for (row, arn) in rows.iter().zip(&authorities) {
        poll_for_status(&emulator, &row.case, arn, "PENDING_CERTIFICATE").await;
    }

    for (row, arn) in rows.iter().zip(&authorities) {
        let case = row.case.as_str();
        let csr = string(
            &emulator
                .ok(
                    case,
                    "GetCertificateAuthorityCsr",
                    &json!({"CertificateAuthorityArn": arn}),
                )
                .await,
            "Csr",
            case,
        );
        // The configuration's other member keeps its own place in the request.
        let usage = requested_key_usage(&csr, case);
        assert_eq!(
            usage.is_some(),
            row.key_usage,
            "case {case:?}: expected a requested keyUsage to be {}, got {usage:?}",
            row.key_usage
        );
        let access = requested_subject_information_access(&csr, case);
        let Some(described) = &row.described else {
            assert!(
                access.is_none(),
                "case {case:?}: a configuration listing no access description must ask for no \
                 subjectInfoAccess extension, got {access:?}"
            );
            continue;
        };
        let access = access.unwrap_or_else(|| {
            panic!("case {case:?}: the published request must ask for a subjectInfoAccess extension")
        });
        assert_eq!(
            access.0.len(),
            described.len(),
            "case {case:?}: expected {} access descriptions, got {:?}",
            described.len(),
            access.0
        );
        for (index, ((method, location), encoded)) in described.iter().zip(&access.0).enumerate() {
            assert_eq!(
                encoded.access_method.to_string(),
                method.oid(),
                "case {case:?}: description {index} expected the access method {method:?}, got \
                 {:?}",
                encoded.access_method
            );
            assert_location(case, index, &encoded.access_location, location);
        }
    }
}
