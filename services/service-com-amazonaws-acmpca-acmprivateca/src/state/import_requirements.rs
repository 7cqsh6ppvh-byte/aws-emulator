// SPDX-License-Identifier: CC0-1.0

//! The requirements an imported CA certificate meets BESIDE being the certificate the CA's
//! own certification request asked for ([`super::imported_certificate`]) and sitting under
//! the chain presented with it ([`super::certificate_chain`]).
//!
//! `ImportCertificateAuthorityCertificate` documents them as "additional requirements apply
//! when you import a CA certificate", and three of them are about the certificate and the
//! chain themselves rather than about the CA's key pair:
//!
//! * WHO signed the certificate has to be the authority the CA's `CertificateAuthorityType`
//!   names — "Only a self-signed certificate can be imported as a root CA" and "A
//!   self-signed certificate cannot be imported as a subordinate CA" — so a root is a trust
//!   anchor that attests its own certificate and a subordinate is an authority some other
//!   authority issued a certificate to. The same rule is what lets this service tell a CA's
//!   own self-signed certificate from one it issued
//!   ([`CertificateAuthorityRecord::is_own_self_signed_serial`]), which is the one
//!   certificate `RevokeCertificate` refuses.
//! * "Your certificate chain must not include the private CA certificate that you are
//!   importing": the chain is the path ABOVE the certificate, so the certificate being
//!   imported is not one of its links.
//! * Only the extensions the operation lists may be marked critical in the certificate or in
//!   any certificate of its chain ([`EXTENSIONS_ALLOWED_CRITICAL`]), and Amazon Web Services
//!   Private CA "will also reject any other extension marked as critical not contained on
//!   the preceding list of allowed extensions".
//!
//! Who signed a certificate is read off the certificate's own issuer name: it is the
//! authority the certificate NAMES as having issued it, compared as the entity it names
//! ([`super::same_distinguished_name`]). The signatures of the path above the certificate are
//! verified where the in-process cryptography provider can verify them
//! ([`super::chains_up_to`]), which is the same limit that module documents for every
//! signature this service judges.

use super::*;

/// The certificate extensions an imported CA certificate, and every certificate of its
/// chain, may mark CRITICAL.
///
/// The list `ImportCertificateAuthorityCertificate` publishes, in the order it publishes it:
/// authority key identifier, basic constraints ("must be marked critical"), certificate
/// policies, extended key usage, inhibit anyPolicy, issuer alternative name, key usage, name
/// constraints, policy mappings, subject alternative name, subject directory attributes,
/// subject key identifier and subject information access. Every other extension — the four
/// the same documentation names (authority information access, CRL distribution points,
/// freshest CRL, policy constraints) and any extension at all outside this list — is
/// rejected when it is marked critical.
pub const EXTENSIONS_ALLOWED_CRITICAL: &[ObjectIdentifier] = &[
    oid::AUTHORITY_KEY_IDENTIFIER,
    oid::BASIC_CONSTRAINTS,
    oid::CERTIFICATE_POLICIES,
    oid::EXTENDED_KEY_USAGE,
    oid::INHIBIT_ANY_POLICY,
    oid::ISSUER_ALT_NAME,
    oid::KEY_USAGE,
    oid::NAME_CONSTRAINTS,
    oid::POLICY_MAPPINGS,
    oid::SUBJECT_ALT_NAME,
    oid::SUBJECT_DIRECTORY_ATTRIBUTES,
    oid::SUBJECT_KEY_IDENTIFIER,
    oid::SUBJECT_INFORMATION_ACCESS,
];

/// Whether `certificate` is self-signed: it names its own subject as its issuer, so no other
/// authority stands above it and the certificate is a trust anchor.
///
/// The names are compared as the entities they name ([`same_distinguished_name`]), the same
/// comparison that answers whether one certificate of a path issued the one below it.
pub fn is_self_signed(certificate: &Certificate) -> bool {
    same_distinguished_name(
        &certificate.tbs_certificate.issuer,
        &certificate.tbs_certificate.subject,
    )
}

/// Whether `chain` carries `certificate` itself.
///
/// Compared as the DER each certificate is, which is what identifies one certificate: the
/// chain is the path above the certificate being imported, so a chain carrying that
/// certificate is not a path at all.
pub fn chain_carries(certificate: &Certificate, chain: &[Certificate]) -> bool {
    let Ok(imported) = certificate.to_der() else {
        return false;
    };
    chain
        .iter()
        .any(|link| link.to_der().is_ok_and(|link| link == imported))
}

/// Whether `certificate`, or any certificate of `chain`, marks an extension critical that is
/// not one of the extensions allowed to be marked critical
/// ([`EXTENSIONS_ALLOWED_CRITICAL`]).
///
/// A certificate that carries the same extension without marking it critical says the same
/// thing to a relying party that recognises it, so only the CRITICAL mark is judged.
pub fn marks_a_disallowed_extension_critical(
    certificate: &Certificate,
    chain: &[Certificate],
) -> bool {
    ::std::iter::once(certificate)
        .chain(chain)
        .any(disallowed_critical_extension)
}

/// Whether one certificate marks an extension critical that may not be.
fn disallowed_critical_extension(certificate: &Certificate) -> bool {
    certificate
        .tbs_certificate
        .extensions
        .iter()
        .flatten()
        .any(|extension| {
            extension.critical && !EXTENSIONS_ALLOWED_CRITICAL.contains(&extension.extn_id)
        })
}

impl CertificateAuthorityRecord {
    /// What tells `certificate` apart from the certificate this CA's
    /// `CertificateAuthorityType` can take, when something does — and `None` when the
    /// authority that signed it is the one this kind of CA's certificate is signed by.
    ///
    /// A ROOT CA is a trust anchor, so its certificate is the one it signed for itself; a
    /// SUBORDINATE CA holds a certificate another authority issued to it, which is the
    /// authority that can revoke that certificate. So the two refusals are mirror images:
    /// a root presenting a certificate some other authority issued, and a subordinate
    /// presenting a self-signed one.
    pub fn signing_requirement_mismatch(
        &self,
        certificate: &Certificate,
    ) -> Option<CertificateMismatch> {
        match (self.ca_type == CA_TYPE_ROOT, is_self_signed(certificate)) {
            (true, false) => Some(CertificateMismatch::RootNotSelfSigned),
            (false, true) => Some(CertificateMismatch::SubordinateSelfSigned),
            _ => None,
        }
    }

    /// The certificate this CA was activated with, decoded, when it holds one this service
    /// can read.
    ///
    /// The ONE decode of that certificate: what the CA reports about the certificate it
    /// holds — its serial number, its validity window, whether it signed itself — is read
    /// off the certificate rather than off a second copy of those values.
    pub fn own_certificate(&self) -> Option<Certificate> {
        let der = parse_pem_block(self.ca_certificate_pem.as_deref()?, PEM_LABEL_CERTIFICATE)?;
        Certificate::from_der(&der).ok()
    }
}
