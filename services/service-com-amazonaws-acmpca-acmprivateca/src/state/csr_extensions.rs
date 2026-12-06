// SPDX-License-Identifier: CC0-1.0

//! The extensions a CA's published certification request ASKS FOR.
//!
//! `CertificateAuthorityConfiguration$CsrExtensions` "Describes the certificate extensions
//! to be added to the certificate signing request (CSR)", and a PKCS#10 request states the
//! extensions it asks for in its `extensionRequest` attribute (RFC 2985 section 5.4.2). So
//! the configuration a CA was created with is what fills that attribute of the request the
//! CA publishes ([`super::derive_csr_pem`]): the signing authority that answers the request
//! reads the key purposes out of it, and a configuration that never reached the request
//! would be accepted and silently dropped.
//!
//! `KeyUsage` is "one or more purposes for which the key contained in the certificate can be
//! used. Default value for each option is false" — nine booleans, which are exactly the
//! named bits of the `keyUsage` extension (RFC 5280 section 4.2.1.3), in the order that
//! section lists them. The request therefore asserts the bits set true in the configuration
//! and no others, and a configuration that asks for no key usage at all leaves the extension
//! out rather than asking for an empty one.
//!
//! `SubjectInformationAccess` "provides a path to additional information pertaining to the
//! CA, such as revocation and policy" — the access descriptions of the `subjectInfoAccess`
//! extension (RFC 5280 section 4.2.2.2), each naming an access method and the location that
//! method is reached at. The request asks for that extension holding the descriptions the
//! configuration lists, in the order it lists them, and a configuration that lists none asks
//! for no such extension.

use super::*;

use ::x509_cert::attr::Attribute;
use ::x509_cert::der::oid::AssociatedOid;
use ::x509_cert::ext::pkix::{
    AccessDescription as AccessDescriptionEntry, KeyUsage as KeyUsageExtension, KeyUsages,
    SubjectInfoAccessSyntax,
};

use crate::ops::types::{AccessDescription, AccessMethod};

/// The attributes the certification request of a CA configured with `csr_extensions`
/// carries: the `extensionRequest` attribute holding the extensions it asks for, or none
/// when the configuration asks for no extension this service encodes.
pub fn requested_extension_attributes(
    csr_extensions: Option<&CsrExtensions>,
) -> Option<SetOfVec<Attribute>> {
    let extensions = requested_extensions(csr_extensions)?;
    let mut values = SetOfVec::new();
    values.insert(Any::from_der(&extensions.to_der().ok()?).ok()?).ok()?;
    let mut attributes = SetOfVec::new();
    attributes
        .insert(Attribute {
            oid: super::oid::EXTENSION_REQUEST,
            values,
        })
        .ok()?;
    Some(attributes)
}

/// The extensions `csr_extensions` asks for, in the order the shape states its members, or
/// `None` when it asks for none.
fn requested_extensions(csr_extensions: Option<&CsrExtensions>) -> Option<Extensions> {
    let configured = csr_extensions?;
    let extensions: Extensions = configured
        .key_usage
        .as_ref()
        .and_then(key_usage_extension)
        .into_iter()
        .chain(
            configured
                .subject_information_access
                .as_deref()
                .and_then(subject_information_access_extension),
        )
        .collect();
    (!extensions.is_empty()).then_some(extensions)
}

/// The `subjectInfoAccess` extension (RFC 5280 section 4.2.2.2) holding the access
/// descriptions `configured` lists, marked non-critical as that section requires
/// ("Conforming CAs MUST mark this extension as non-critical").
///
/// `None` when the list states no description this service can encode: an extension whose
/// SEQUENCE OF holds nothing is not a path to information, so it is left out rather than
/// asked for empty — the same way a key usage asserting no bit is.
fn subject_information_access_extension(configured: &[AccessDescription]) -> Option<Extension> {
    let described: Vec<AccessDescriptionEntry> =
        configured.iter().filter_map(access_description).collect();
    if described.is_empty() {
        return None;
    }
    Some(Extension {
        extn_id: SubjectInfoAccessSyntax::OID,
        critical: false,
        extn_value: OctetString::new(SubjectInfoAccessSyntax(described).to_der().ok()?).ok()?,
    })
}

/// One supplied `AccessDescription` as the ASN.1 `AccessDescription` of RFC 5280 section
/// 4.2.2.2: "the type and format of `AccessDescription` information" as the access method,
/// and "the location of `AccessDescription` information" as the general name it is reached
/// at, encoded by the ONE encoder of a supplied general name
/// ([`super::general_name`]).
fn access_description(described: &AccessDescription) -> Option<AccessDescriptionEntry> {
    Some(AccessDescriptionEntry {
        access_method: access_method_oid(&described.access_method)?,
        access_location: general_name(&described.access_location)?,
    })
}

/// The object identifier an `AccessMethod` names.
///
/// "Only one of `CustomObjectIdentifier` or `AccessMethodType` may be provided"
/// (`AccessMethod` docs), so a method that carries an identifier of its own states it
/// directly, and otherwise the named type is what states it: the access methods of the
/// `id-ad` arc that `AccessMethodType` publishes — `id-ad-caRepository` (RFC 5280 section
/// 4.2.2.2), `id-ad-rpkiManifest` (RFC 6487 section 4.8.8.1) and `id-ad-rpkiNotify` (RFC
/// 8182 section 3.2).
///
/// `None` when the method names neither, or names an identifier that is not one.
fn access_method_oid(method: &AccessMethod) -> Option<ObjectIdentifier> {
    if let Some(custom) = method
        .custom_object_identifier
        .as_deref()
        .filter(|identifier| !identifier.is_empty())
    {
        return ObjectIdentifier::new(custom).ok();
    }
    Some(match method.access_method_type.as_deref()? {
        "CA_REPOSITORY" => super::oid::CA_REPOSITORY_ACCESS_METHOD,
        "RESOURCE_PKI_MANIFEST" => super::oid::RESOURCE_PKI_MANIFEST_ACCESS_METHOD,
        "RESOURCE_PKI_NOTIFY" => super::oid::RESOURCE_PKI_NOTIFY_ACCESS_METHOD,
        _ => return None,
    })
}

/// The `keyUsage` extension (RFC 5280 section 4.2.1.3) that asserts the named bits
/// `configured` sets, marked critical as that section has a conforming authority mark this
/// extension ("When present, conforming CAs SHOULD mark this extension as critical").
///
/// The ONE encoder of those bits: the extensions a CA's certification request ASKS FOR are
/// built from it, and so are the ones a certificate template DEFINES
/// ([`super::KeyUsageDefinition`]).
///
/// `None` when no member is set: a key usage that permits nothing is not a purpose to ask
/// for, and RFC 5280 forbids an extension whose bit string asserts no bit.
pub(crate) fn key_usage_extension(configured: &KeyUsage) -> Option<Extension> {
    let mut usage = KeyUsageExtension(Default::default());
    for (asked_for, bit) in [
        (configured.digital_signature, KeyUsages::DigitalSignature),
        (configured.non_repudiation, KeyUsages::NonRepudiation),
        (configured.key_encipherment, KeyUsages::KeyEncipherment),
        (configured.data_encipherment, KeyUsages::DataEncipherment),
        (configured.key_agreement, KeyUsages::KeyAgreement),
        (configured.key_cert_sign, KeyUsages::KeyCertSign),
        (configured.crl_sign, KeyUsages::CRLSign),
        (configured.encipher_only, KeyUsages::EncipherOnly),
        (configured.decipher_only, KeyUsages::DecipherOnly),
    ] {
        if asked_for {
            usage.0 |= bit;
        }
    }
    if usage.0.is_empty() {
        return None;
    }
    Some(Extension {
        extn_id: KeyUsageExtension::OID,
        critical: true,
        extn_value: OctetString::new(usage.to_der().ok()?).ok()?,
    })
}
