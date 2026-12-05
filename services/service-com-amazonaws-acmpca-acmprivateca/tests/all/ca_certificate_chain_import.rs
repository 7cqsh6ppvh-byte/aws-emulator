// SPDX-License-Identifier: CC0-1.0

//! What `ImportCertificateAuthorityCertificate` requires of the CA certificate presented to
//! a private CA and of the CHAIN presented beside it.
//!
//! The first rule under test: a CA certificate presented with a `CertificateChain` must chain
//! up to it — walking the presented certificate and then the chain in the order it was
//! supplied, every certificate's issuer is the subject of the one after it and carries a
//! signature that one made. A certificate that does not is refused as the modelled
//! certificate mismatch, with the sentence about the chain, and the CA keeps waiting for its
//! certificate: nothing is installed, so it still answers no certificate of its own. The
//! SAME certificate presented with the chain that did sign it activates the CA, which is
//! what says the refusal was about the chain and not about the certificate.
//!
//! The rows span what can diverge in a path: an authority that did not sign it, an authority
//! with the signer's name and another key, a chain of the right certificates in the wrong
//! order, a chain missing the link above the certificate, and a self-signed certificate
//! presented with a chain at all — against the paths that do hold: the one-certificate chain
//! that signed it, the two-certificate chain up to a root, and no chain at all under a
//! self-signed certificate.
//!
//! The three further requirements the same operation documents for an imported CA
//! certificate are under test in the second half of this suite, each with its own table:
//!
//! * who signed the certificate has to be the authority the CA's `CertificateAuthorityType`
//!   names — "Only a self-signed certificate can be imported as a root CA" and "A
//!   self-signed certificate cannot be imported as a subordinate CA";
//! * "Your certificate chain must not include the private CA certificate that you are
//!   importing";
//! * only the extensions that documentation lists may be marked CRITICAL in the imported
//!   certificate or in any certificate of its chain, Private CA rejecting "any other
//!   extension marked as critical not contained on the preceding list of allowed
//!   extensions".
//!
//! The authorities are built here, out of a real key pair and real signatures, so a chain
//! this suite presents is a path whose signatures a verifier accepts or rejects on their own
//! merits rather than on anything this crate wrote.

use std::time::{Duration, Instant, SystemTime};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use x509_cert::der::asn1::{BitString, OctetString};
use x509_cert::der::{DecodePem, Encode};
use x509_cert::ext::{Extension, Extensions};
use x509_cert::name::Name;
use x509_cert::request::CertReq;
use x509_cert::spki::{AlgorithmIdentifierOwned, ObjectIdentifier, SubjectPublicKeyInfoOwned};
use x509_cert::time::{Time, Validity};
use x509_cert::{Certificate, TbsCertificate, Version};

use crate::private_ca_lifecycle::{
    blob, ca_certificate_for, certificate_der, certificate_over_carrying, pem_of_bytes,
    rcgen_subject, request_of, root_ca_request, string, subordinate_ca_request, Emulator,
};
use crate::resource_policy::error_message;

/// The sentence Amazon Web Services Private CA answers a chain mismatch with: fixed text in
/// full, written out here rather than read off the service's own constant so a change to
/// either has to be made in both.
const CHAIN_MISMATCH_MESSAGE: &str = "Certificate does not chain up to certificate chain provided.";

/// `ecdsa-with-SHA256` (RFC 5758 section 3.2): the algorithm every certificate an authority
/// of this suite signs names, which is the pairing its P-256 key makes a signature under.
const ECDSA_WITH_SHA256: &str = "1.2.840.10045.4.3.2";

/// How long a poll for a due transition may take before the suite gives up. Generous: it
/// bounds a wait for a CONDITION, and the condition is the service's own settling.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A signing authority a row of this suite presents a chain of: a key pair, and the
/// certificate that publishes it.
pub(crate) struct Authority {
    /// The certificate that publishes this authority's key — self-signed, or signed by the
    /// authority above it ([`Authority::issued_by`]).
    certificate: Certificate,
    /// The private key, as the PKCS#8 `PrivateKeyInfo` the signer reads it back from. Never
    /// leaves this struct.
    private_key: Vec<u8>,
}

impl Authority {
    /// A new authority whose certificate is self-signed, so it stands as a trust anchor.
    pub(crate) fn new(common_name: &str) -> Self {
        let key = rcgen::KeyPair::generate().expect("a key pair");
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("parameters");
        params.distinguished_name = rcgen_subject(common_name);
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let certificate = params
            .self_signed(&key)
            .expect("a self-signed certificate")
            .pem();
        Self {
            certificate: Certificate::from_pem(&certificate).expect("it is an X.509 certificate"),
            private_key: key.serialize_der(),
        }
    }

    /// A new authority whose certificate `parent` signed, so the two are a path of two.
    pub(crate) fn issued_by(parent: &Authority, common_name: &str) -> Self {
        Self::issued_by_carrying(parent, common_name, None)
    }

    /// The same authority, whose certificate carries `extensions`: what a row that presents a
    /// CHAIN whose own certificates carry extensions is built from.
    pub(crate) fn issued_by_carrying(
        parent: &Authority,
        common_name: &str,
        extensions: Option<Extensions>,
    ) -> Self {
        let mut authority = Self::new(common_name);
        authority.certificate = parent.certificate_over(
            &authority.certificate.tbs_certificate.subject,
            &authority.certificate.tbs_certificate.subject_public_key_info,
            extensions,
        );
        authority
    }

    /// This authority's certificate, PEM-encoded, as a chain carrying it alone.
    pub(crate) fn chain(&self) -> String {
        pem_of_bytes(
            "CERTIFICATE",
            &self.certificate.to_der().expect("the certificate encodes"),
        )
    }

    /// The CA certificate this authority issues for the certification request `csr`: a
    /// certificate over the subject and the public key that request published — which is
    /// what makes it the certificate of the CA that published it — issued by this authority.
    pub(crate) fn certificate_for(&self, csr: &str) -> String {
        self.certificate_for_carrying(csr, None)
    }

    /// The same certificate, carrying `extensions`.
    pub(crate) fn certificate_for_carrying(
        &self,
        csr: &str,
        extensions: Option<Extensions>,
    ) -> String {
        let request = CertReq::from_pem(csr).expect("a PKCS#10 certification request");
        let certificate =
            self.certificate_over(&request.info.subject, &request.info.public_key, extensions);
        pem_of_bytes(
            "CERTIFICATE",
            &certificate.to_der().expect("the certificate encodes"),
        )
    }

    /// A certificate over `subject` and `key`, issued by this authority: its issuer is this
    /// authority's subject and its signature is one this authority's private key made over
    /// the certificate body (RFC 5280 section 4.1.1.3).
    ///
    /// Its validity window reaches a century ahead, because a CA activated with it reports
    /// that window as its own and a certificate the CA then issues may not outlive it
    /// (`IssueCertificateRequest$Validity`).
    fn certificate_over(
        &self,
        subject: &Name,
        key: &SubjectPublicKeyInfoOwned,
        extensions: Option<Extensions>,
    ) -> Certificate {
        let algorithm = AlgorithmIdentifierOwned {
            oid: ObjectIdentifier::new(ECDSA_WITH_SHA256).expect("a signature algorithm"),
            parameters: None,
        };
        let not_before = SystemTime::now() - Duration::from_secs(3600);
        let not_after = not_before + Duration::from_secs(100 * 365 * 24 * 3600);
        let tbs_certificate = TbsCertificate {
            version: Version::V3,
            serial_number: x509_cert::serial_number::SerialNumber::new(&next_serial())
                .expect("a serial number"),
            signature: algorithm.clone(),
            issuer: self.certificate.tbs_certificate.subject.clone(),
            validity: Validity {
                not_before: Time::try_from(not_before).expect("a representable date"),
                not_after: Time::try_from(not_after).expect("a representable date"),
            },
            subject: subject.clone(),
            subject_public_key_info: key.clone(),
            issuer_unique_id: None,
            subject_unique_id: None,
            extensions,
        };
        let body = tbs_certificate.to_der().expect("the body encodes");
        let signature = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.private_key)
            .expect("the authority's key pair loads")
            .sign(&SystemRandom::new(), &body)
            .expect("the authority signs");
        Certificate {
            tbs_certificate,
            signature_algorithm: algorithm,
            signature: BitString::from_bytes(signature.as_ref()).expect("signature bits"),
        }
    }
}

/// A distinct eight-byte serial for every certificate this suite builds, so two of them are
/// never the same certificate.
fn next_serial() -> [u8; 8] {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 40);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .to_be_bytes()
}

/// Create a CA of `kind` and answer its ARN, without waiting for anything: every CA a test
/// needs is created first, so one poll covers them all.
async fn create_ca(emulator: &Emulator, case: &str, common_name: &str, kind: Kind) -> String {
    let request = match kind {
        Kind::Root => root_ca_request(common_name),
        Kind::Subordinate => subordinate_ca_request(common_name),
    };
    let created = emulator
        .ok(case, "CreateCertificateAuthority", &request)
        .await;
    string(&created, "CertificateAuthorityArn", case)
}

/// The `CertificateAuthorityType` a row creates its CA with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A trust anchor, which takes only the certificate it signed itself.
    Root,
    /// An authority below another, which takes only a certificate that one issued to it.
    Subordinate,
}

/// The kind of CA the certificate a row presents belongs to: a certificate one of this
/// suite's authorities signed is a SUBORDINATE CA's, and a self-signed one a ROOT CA's, which
/// is what the import's own signing requirements allow.
fn kind_of(issuer: Option<&Authority>) -> Kind {
    match issuer {
        Some(_) => Kind::Subordinate,
        None => Kind::Root,
    }
}

/// Poll `DescribeCertificateAuthority` until the CA reports `status`.
///
/// A new CA settles into `PENDING_CERTIFICATE` on the clock, so the suite looks again until
/// the condition holds rather than waiting a span of its own.
async fn poll_for_status(emulator: &Emulator, case: &str, arn: &str, status: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = reported_status(emulator, case, arn).await;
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

/// The status the CA `arn` reports.
async fn reported_status(emulator: &Emulator, case: &str, arn: &str) -> String {
    let described = emulator
        .ok(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    string(&described["CertificateAuthority"], "Status", case)
}

/// The certification request a CA published.
async fn published_csr(emulator: &Emulator, case: &str, arn: &str) -> String {
    let reported = emulator
        .ok(
            case,
            "GetCertificateAuthorityCsr",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    string(&reported, "Csr", case)
}

/// An `ImportCertificateAuthorityCertificate` body, with a chain when one is presented.
fn import(arn: &str, certificate: &str, chain: Option<&str>) -> Value {
    let mut body = json!({"CertificateAuthorityArn": arn, "Certificate": blob(certificate)});
    if let Some(chain) = chain {
        body["CertificateChain"] = blob(chain);
    }
    body
}

/// A certificate that does not chain up to the chain presented with it is refused, and the
/// CA takes nothing from the refusal.
#[tokio::test]
async fn a_ca_certificate_must_chain_up_to_the_chain_presented_with_it() {
    let emulator = Emulator::new();

    // The authority that signs the certificate under test, and the ones a row presents
    // instead of it: one with ANOTHER name, and one with the signer's own name over another
    // key pair.
    let signer = Authority::new("chain-signer");
    let stranger = Authority::new("another-signer");
    let impostor = Authority::new("chain-signer");
    // And a two-level hierarchy, for the rows about the order and the links of a path.
    let root = Authority::new("chain-root");
    let intermediate = Authority::issued_by(&root, "chain-intermediate");

    // (the case, which authority signs the certificate, the chain presented)
    #[allow(clippy::type_complexity)]
    let rows: Vec<(&'static str, Option<&Authority>, Option<String>)> = vec![
        (
            "the chain of an authority that did not sign it",
            Some(&signer),
            Some(stranger.chain()),
        ),
        (
            "a chain naming the signer over another key pair",
            Some(&signer),
            Some(impostor.chain()),
        ),
        (
            "the certificates of its own path, in the wrong order",
            Some(&intermediate),
            Some(format!("{}{}", root.chain(), intermediate.chain())),
        ),
        (
            "a path missing the link above the certificate",
            Some(&intermediate),
            Some(root.chain()),
        ),
        (
            "a self-signed certificate presented with a chain",
            None,
            Some(signer.chain()),
        ),
    ];

    // Every CA is created first and polled once: a CA settles on the clock, and the rows
    // are independent of one another.
    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, (case, issuer, _)) in rows.iter().enumerate() {
        authorities.push(
            create_ca(
                &emulator,
                case,
                &format!("chain-refused-{index}"),
                kind_of(*issuer),
            )
            .await,
        );
    }
    for (case, arn) in rows.iter().map(|(case, _, _)| *case).zip(&authorities) {
        poll_for_status(&emulator, case, arn, "PENDING_CERTIFICATE").await;
    }

    for ((case, issuer, chain), arn) in rows.iter().zip(&authorities) {
        let csr = published_csr(&emulator, case, arn).await;
        let certificate = match issuer {
            Some(issuer) => issuer.certificate_for(&csr),
            None => ca_certificate_for(&csr),
        };
        let answer = emulator
            .refused(
                case,
                "ImportCertificateAuthorityCertificate",
                &import(arn, &certificate, chain.as_deref()),
                "CertificateMismatchException",
            )
            .await;
        let message = error_message(&answer, case);
        assert_eq!(
            message, CHAIN_MISMATCH_MESSAGE,
            "case {case:?}: expected the sentence about the chain, got {message:?}"
        );

        // The CA took nothing: it still waits for its certificate, and still answers none.
        let described = emulator
            .ok(case, "DescribeCertificateAuthority", &json!({"CertificateAuthorityArn": arn}))
            .await;
        assert_eq!(
            string(&described["CertificateAuthority"], "Status", case),
            "PENDING_CERTIFICATE",
            "case {case:?}: a refused import must leave the CA waiting for its certificate"
        );
        let refused = emulator
            .refused(
                case,
                "GetCertificateAuthorityCertificate",
                &json!({"CertificateAuthorityArn": arn}),
                "InvalidStateException",
            )
            .await;
        let message = error_message(&refused, case);
        assert_eq!(
            message,
            format!(
                "The certificate authority {arn} is not in the correct state to have a \
                 certificate signing request."
            ),
            "case {case:?}: expected the state sentence naming the CA, got {message:?}"
        );
    }

    // The SAME certificate, presented with the chain that DID sign it, activates the CA:
    // which is what says every refusal above was about the chain.
    let case = "the chain that signed it, after the refusals";
    let arn = &authorities[0];
    let csr = published_csr(&emulator, case, arn).await;
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &import(arn, &signer.certificate_for(&csr), Some(&signer.chain())),
        )
        .await;
    let described = emulator
        .ok(case, "DescribeCertificateAuthority", &json!({"CertificateAuthorityArn": arn}))
        .await;
    assert_eq!(
        string(&described["CertificateAuthority"], "Status", case),
        "ACTIVE",
        "case {case:?}: the certificate with its own chain must activate the CA"
    );
}

/// A certificate presented with a path that holds is taken, and reads back with the chain
/// it was presented with.
#[tokio::test]
async fn a_certificate_presented_with_the_path_that_holds_is_taken() {
    let emulator = Emulator::new();

    let signer = Authority::new("accepted-signer");
    let root = Authority::new("accepted-root");
    let intermediate = Authority::issued_by(&root, "accepted-intermediate");

    // (the case, which authority signs the certificate, the chain presented)
    let rows: Vec<(&'static str, Option<&Authority>, Option<String>)> = vec![
        (
            "the one-certificate chain that signed it",
            Some(&signer),
            Some(signer.chain()),
        ),
        (
            "the two-certificate chain up to its root",
            Some(&intermediate),
            Some(format!("{}{}", intermediate.chain(), root.chain())),
        ),
        (
            "a self-signed certificate with no chain at all",
            None,
            None,
        ),
        (
            "a self-signed certificate with an empty chain",
            None,
            Some(String::new()),
        ),
    ];

    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, (case, issuer, _)) in rows.iter().enumerate() {
        authorities.push(
            create_ca(
                &emulator,
                case,
                &format!("chain-taken-{index}"),
                kind_of(*issuer),
            )
            .await,
        );
    }
    for (case, arn) in rows.iter().map(|(case, _, _)| *case).zip(&authorities) {
        poll_for_status(&emulator, case, arn, "PENDING_CERTIFICATE").await;
    }

    for ((case, issuer, chain), arn) in rows.iter().zip(&authorities) {
        let csr = published_csr(&emulator, case, arn).await;
        let certificate = match issuer {
            Some(issuer) => issuer.certificate_for(&csr),
            None => ca_certificate_for(&csr),
        };
        emulator
            .ok(
                case,
                "ImportCertificateAuthorityCertificate",
                &import(arn, &certificate, chain.as_deref()),
            )
            .await;
        let described = emulator
            .ok(case, "DescribeCertificateAuthority", &json!({"CertificateAuthorityArn": arn}))
            .await;
        assert_eq!(
            string(&described["CertificateAuthority"], "Status", case),
            "ACTIVE",
            "case {case:?}: a certificate whose path holds must activate the CA"
        );

        // And it reads back as the certificate and the chain that were presented.
        let read_back = emulator
            .ok(
                case,
                "GetCertificateAuthorityCertificate",
                &json!({"CertificateAuthorityArn": arn}),
            )
            .await;
        assert_eq!(
            certificate_der(&string(&read_back, "Certificate", case), case),
            certificate_der(&certificate, case),
            "case {case:?}: the CA certificate reads back as the one imported"
        );
        let presented_chain: Vec<Vec<u8>> = chain
            .as_deref()
            .filter(|chain| !chain.is_empty())
            .map(|chain| {
                Certificate::load_pem_chain(chain.as_bytes())
                    .expect("the chain under test is a PEM chain")
                    .iter()
                    .map(|certificate| certificate.to_der().expect("it re-encodes"))
                    .collect()
            })
            .unwrap_or_default();
        let read_back_chain: Vec<Vec<u8>> = read_back
            .get("CertificateChain")
            .and_then(Value::as_str)
            .map(|chain| {
                Certificate::load_pem_chain(chain.as_bytes())
                    .expect("the chain reads back as a PEM chain")
                    .iter()
                    .map(|certificate| certificate.to_der().expect("it re-encodes"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            read_back_chain, presented_chain,
            "case {case:?}: the chain reads back as the certificates presented"
        );
    }
}

// ---------------------------------------------------------------------------
// The further requirements the import documents for a CA certificate: who signed it, that
// the chain is the path ABOVE it, and which extensions either may mark critical.
// ---------------------------------------------------------------------------

/// What Amazon Web Services Private CA answers a certificate presented to a ROOT CA that some
/// other authority issued, and what it answers a self-signed certificate presented to a
/// SUBORDINATE CA: the two requirements as the operation publishes them. Written out here
/// rather than read off the service's own constants, so a change to either has to be made in
/// both.
const ROOT_NOT_SELF_SIGNED_MESSAGE: &str =
    "Only a self-signed certificate can be imported as a root CA.";
const SUBORDINATE_SELF_SIGNED_MESSAGE: &str =
    "A self-signed certificate cannot be imported as a subordinate CA.";

/// What it answers a chain that carries the certificate being imported.
const CHAIN_CARRIES_THE_CERTIFICATE_MESSAGE: &str =
    "Your certificate chain must not include the private CA certificate that you are \
     importing.";

/// What it answers a certificate, or a chain, whose fields it rejects — here an extension
/// marked critical that may not be.
const MALFORMED_CERTIFICATE_MESSAGE: &str = "Malformed certificate.";

// The extension object identifiers below are the ones
// `ImportCertificateAuthorityCertificate` names in its two lists — the extensions it allows
// to be marked critical in an imported CA certificate or chain, and the four it names as
// rejected when they are marked critical — each with the RFC 5280 section that defines it. An
// extension of NO list, marked critical, is rejected too, which is what the last rows below
// present.
/// `keyUsage` (section 4.2.1.3), allowed critical — and marked critical by a conforming CA.
const KEY_USAGE: &str = "2.5.29.15";
/// `basicConstraints` (section 4.2.1.9), allowed critical: "must be marked critical".
const BASIC_CONSTRAINTS: &str = "2.5.29.19";
/// `nameConstraints` (section 4.2.1.10), allowed critical.
const NAME_CONSTRAINTS: &str = "2.5.29.30";
/// `subjectInfoAccess` (section 4.2.2.2), allowed critical.
const SUBJECT_INFORMATION_ACCESS: &str = "1.3.6.1.5.5.7.1.11";
/// `authorityInfoAccess` (section 4.2.2.1), rejected when marked critical.
const AUTHORITY_INFORMATION_ACCESS: &str = "1.3.6.1.5.5.7.1.1";
/// `cRLDistributionPoints` (section 4.2.1.13), rejected when marked critical.
const CRL_DISTRIBUTION_POINTS: &str = "2.5.29.31";
/// `freshestCRL` (section 4.2.1.15), rejected when marked critical.
const FRESHEST_CRL: &str = "2.5.29.46";
/// `policyConstraints` (section 4.2.1.11), rejected when marked critical.
const POLICY_CONSTRAINTS: &str = "2.5.29.36";
/// An extension of neither list: the certificate-transparency poison extension of RFC 6962
/// section 3.1, which is "any other extension marked as critical".
const OUTSIDE_EVERY_LIST: &str = "1.3.6.1.4.1.11129.2.4.3";

/// One extension carrying `oid`, marked critical or not.
///
/// Only the identifier and the critical mark decide the rules under test, so the value is the
/// shortest DER a value can be: the empty SEQUENCE.
fn extension(oid: &str, critical: bool) -> Extensions {
    vec![Extension {
        extn_id: ObjectIdentifier::new(oid).expect("an object identifier"),
        critical,
        extn_value: OctetString::new(vec![0x30, 0x00]).expect("an extension value"),
    }]
}

/// A self-signed CA certificate over the subject and public key `csr` published, carrying
/// `extensions`.
fn self_signed_carrying(csr: &str, extensions: Option<Extensions>) -> String {
    let request = request_of(csr, "a CA certification request");
    certificate_over_carrying(
        &request.info.subject,
        &request.info.public_key,
        &request.algorithm,
        extensions,
    )
}

/// Import `certificate` and require the modelled refusal `code` carrying `message`, then show
/// the CA took nothing from it.
async fn refused_import(
    emulator: &Emulator,
    case: &str,
    arn: &str,
    certificate: &str,
    chain: Option<&str>,
    code: &str,
    message: &str,
) {
    let answer = emulator
        .refused(
            case,
            "ImportCertificateAuthorityCertificate",
            &import(arn, certificate, chain),
            code,
        )
        .await;
    let answered = error_message(&answer, case);
    assert_eq!(
        answered, message,
        "case {case:?}: expected the sentence of the requirement, got {answered:?}"
    );
    let held = reported_status(emulator, case, arn).await;
    assert_eq!(
        held, "PENDING_CERTIFICATE",
        "case {case:?}: a refused import must leave the CA waiting for its certificate, it \
         reports {held:?}"
    );
}

/// Import `certificate` and require the CA to be activated by it.
async fn accepted_import(
    emulator: &Emulator,
    case: &str,
    arn: &str,
    certificate: &str,
    chain: Option<&str>,
) {
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &import(arn, certificate, chain),
        )
        .await;
    let held = reported_status(emulator, case, arn).await;
    assert_eq!(
        held, "ACTIVE",
        "case {case:?}: the certificate this kind of CA takes must activate it, it reports \
         {held:?}"
    );
}

/// Which authority signed a CA certificate is what decides whether the CA may take it: a ROOT
/// CA takes only the certificate it signed itself, a SUBORDINATE CA only one another authority
/// issued to it.
#[tokio::test]
async fn the_authority_that_signed_a_ca_certificate_must_be_the_one_the_ca_kind_names() {
    let emulator = Emulator::new();

    // The authorities a row presents a foreign-signed certificate from: one standing on its
    // own, and a two-level hierarchy whose intermediate signs.
    let signer = Authority::new("signing-authority");
    let root = Authority::new("hierarchy-root");
    let intermediate = Authority::issued_by(&root, "hierarchy-intermediate");

    // (the case, the kind of CA, the authority that signs the certificate presented — none
    // for a self-signed one — the chain presented, and the sentence the import is refused
    // with, or none for a row that is taken)
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        &'static str,
        Kind,
        Option<&Authority>,
        Option<String>,
        Option<&'static str>,
    )> = vec![
        (
            "a root CA taking the certificate it signed itself",
            Kind::Root,
            None,
            None,
            None,
        ),
        (
            "a root CA presented a certificate another authority issued",
            Kind::Root,
            Some(&signer),
            Some(signer.chain()),
            Some(ROOT_NOT_SELF_SIGNED_MESSAGE),
        ),
        (
            "a root CA presented a certificate an intermediate issued",
            Kind::Root,
            Some(&intermediate),
            Some(format!("{}{}", intermediate.chain(), root.chain())),
            Some(ROOT_NOT_SELF_SIGNED_MESSAGE),
        ),
        (
            "a root CA presented a self-signed certificate with an empty chain",
            Kind::Root,
            None,
            Some(String::new()),
            None,
        ),
        (
            "a subordinate CA presented a self-signed certificate",
            Kind::Subordinate,
            None,
            None,
            Some(SUBORDINATE_SELF_SIGNED_MESSAGE),
        ),
        (
            "a subordinate CA presented a self-signed certificate with a chain beside it",
            Kind::Subordinate,
            None,
            Some(signer.chain()),
            Some(SUBORDINATE_SELF_SIGNED_MESSAGE),
        ),
        (
            "a subordinate CA taking the certificate an authority issued it",
            Kind::Subordinate,
            Some(&signer),
            Some(signer.chain()),
            None,
        ),
        (
            "a subordinate CA taking the certificate an intermediate issued it",
            Kind::Subordinate,
            Some(&intermediate),
            Some(format!("{}{}", intermediate.chain(), root.chain())),
            None,
        ),
    ];

    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, (case, kind, _, _, _)) in rows.iter().enumerate() {
        authorities
            .push(create_ca(&emulator, case, &format!("signed-by-{index}"), *kind).await);
    }
    for ((case, _, _, _, _), arn) in rows.iter().zip(&authorities) {
        poll_for_status(&emulator, case, arn, "PENDING_CERTIFICATE").await;
    }

    for ((case, kind, issuer, chain, refusal), arn) in rows.iter().zip(&authorities) {
        let csr = published_csr(&emulator, case, arn).await;
        let certificate = match issuer {
            Some(issuer) => issuer.certificate_for(&csr),
            None => ca_certificate_for(&csr),
        };
        match refusal {
            Some(message) => {
                refused_import(
                    &emulator,
                    case,
                    arn,
                    &certificate,
                    chain.as_deref(),
                    "CertificateMismatchException",
                    message,
                )
                .await;
                // And the SAME CA takes the certificate its own kind allows, which is what
                // says the refusal was about who signed the one presented.
                match kind {
                    Kind::Root => {
                        accepted_import(&emulator, case, arn, &ca_certificate_for(&csr), None)
                            .await;
                    }
                    Kind::Subordinate => {
                        accepted_import(
                            &emulator,
                            case,
                            arn,
                            &signer.certificate_for(&csr),
                            Some(&signer.chain()),
                        )
                        .await;
                    }
                }
            }
            None => accepted_import(&emulator, case, arn, &certificate, chain.as_deref()).await,
        }
    }
}

/// Where the certificate being imported sits in the chain a row presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// The chain is that certificate and nothing else.
    Alone,
    /// The certificate first, then the authority that signed it.
    First,
    /// The authority that signed it first, then the certificate.
    Last,
}

/// The chain presented beside a CA certificate is the path ABOVE it, so a chain carrying the
/// certificate being imported is refused — wherever in the chain it sits.
#[tokio::test]
async fn a_chain_must_not_carry_the_certificate_being_imported() {
    let emulator = Emulator::new();

    let signer = Authority::new("carried-signer");

    // (the case, the kind of CA, whether the certificate is one the authority signed, where
    // the certificate itself sits in the chain presented)
    let rows: Vec<(&'static str, Kind, bool, Placement)> = vec![
        (
            "a root CA presented its own certificate as its chain",
            Kind::Root,
            false,
            Placement::Alone,
        ),
        (
            "a subordinate CA presented its certificate below the signer",
            Kind::Subordinate,
            true,
            Placement::First,
        ),
        (
            "a subordinate CA presented its certificate above the signer",
            Kind::Subordinate,
            true,
            Placement::Last,
        ),
    ];

    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, (case, kind, _, _)) in rows.iter().enumerate() {
        authorities
            .push(create_ca(&emulator, case, &format!("chain-carries-{index}"), *kind).await);
    }
    for ((case, _, _, _), arn) in rows.iter().zip(&authorities) {
        poll_for_status(&emulator, case, arn, "PENDING_CERTIFICATE").await;
    }

    for ((case, kind, signed, placement), arn) in rows.iter().zip(&authorities) {
        let csr = published_csr(&emulator, case, arn).await;
        let certificate = if *signed {
            signer.certificate_for(&csr)
        } else {
            ca_certificate_for(&csr)
        };
        let above = signer.chain();
        let chain = match placement {
            Placement::Alone => certificate.clone(),
            Placement::First => format!("{certificate}{above}"),
            Placement::Last => format!("{above}{certificate}"),
        };
        refused_import(
            &emulator,
            case,
            arn,
            &certificate,
            Some(&chain),
            "CertificateMismatchException",
            CHAIN_CARRIES_THE_CERTIFICATE_MESSAGE,
        )
        .await;

        // The same certificate, presented with the path above it alone, is taken.
        match kind {
            Kind::Root => accepted_import(&emulator, case, arn, &certificate, None).await,
            Kind::Subordinate => {
                accepted_import(&emulator, case, arn, &certificate, Some(&above)).await;
            }
        }
    }
}

/// An extension marked critical in an imported CA certificate is rejected unless it is one of
/// the extensions allowed to be marked critical; the same extension left non-critical is
/// taken.
#[tokio::test]
async fn only_the_listed_extensions_may_be_marked_critical_in_the_certificate() {
    let emulator = Emulator::new();

    // (the case, the extension's identifier, whether it is marked critical, the sentence the
    // import is refused with — none for a row that is taken)
    let rows: Vec<(&'static str, &'static str, bool, Option<&'static str>)> = vec![
        ("critical basic constraints", BASIC_CONSTRAINTS, true, None),
        ("critical key usage", KEY_USAGE, true, None),
        ("critical name constraints", NAME_CONSTRAINTS, true, None),
        (
            "critical subject information access",
            SUBJECT_INFORMATION_ACCESS,
            true,
            None,
        ),
        (
            "critical authority information access",
            AUTHORITY_INFORMATION_ACCESS,
            true,
            Some(MALFORMED_CERTIFICATE_MESSAGE),
        ),
        (
            "critical CRL distribution points",
            CRL_DISTRIBUTION_POINTS,
            true,
            Some(MALFORMED_CERTIFICATE_MESSAGE),
        ),
        (
            "critical freshest CRL",
            FRESHEST_CRL,
            true,
            Some(MALFORMED_CERTIFICATE_MESSAGE),
        ),
        (
            "critical policy constraints",
            POLICY_CONSTRAINTS,
            true,
            Some(MALFORMED_CERTIFICATE_MESSAGE),
        ),
        (
            "an extension of no list at all, marked critical",
            OUTSIDE_EVERY_LIST,
            true,
            Some(MALFORMED_CERTIFICATE_MESSAGE),
        ),
        (
            "CRL distribution points left non-critical",
            CRL_DISTRIBUTION_POINTS,
            false,
            None,
        ),
        (
            "an extension of no list at all, left non-critical",
            OUTSIDE_EVERY_LIST,
            false,
            None,
        ),
    ];

    let mut authorities: Vec<String> = Vec::with_capacity(rows.len());
    for (index, (case, _, _, _)) in rows.iter().enumerate() {
        authorities
            .push(create_ca(&emulator, case, &format!("critical-{index}"), Kind::Root).await);
    }
    for ((case, _, _, _), arn) in rows.iter().zip(&authorities) {
        poll_for_status(&emulator, case, arn, "PENDING_CERTIFICATE").await;
    }

    for ((case, oid, critical, refusal), arn) in rows.iter().zip(&authorities) {
        let csr = published_csr(&emulator, case, arn).await;
        let certificate = self_signed_carrying(&csr, Some(extension(oid, *critical)));
        match refusal {
            Some(message) => {
                refused_import(
                    &emulator,
                    case,
                    arn,
                    &certificate,
                    None,
                    "MalformedCertificateException",
                    message,
                )
                .await;
                // The same extension, left non-critical, the same CA takes: what the rule is
                // about is the critical mark.
                accepted_import(
                    &emulator,
                    case,
                    arn,
                    &self_signed_carrying(&csr, Some(extension(oid, false))),
                    None,
                )
                .await;
            }
            None => accepted_import(&emulator, case, arn, &certificate, None).await,
        }
    }
}

/// The same rule over the CHAIN: a certificate of the chain that marks a disallowed extension
/// critical is rejected, although the certificate being imported marks none.
#[tokio::test]
async fn only_the_listed_extensions_may_be_marked_critical_in_the_chain() {
    let emulator = Emulator::new();

    // A path of two whose INTERMEDIATE marks a disallowed extension critical, and the same
    // path whose intermediate leaves that extension non-critical.
    let root = Authority::new("chain-critical-root");
    let rejected = Authority::issued_by_carrying(
        &root,
        "chain-critical-intermediate",
        Some(extension(CRL_DISTRIBUTION_POINTS, true)),
    );
    let allowed = Authority::issued_by_carrying(
        &root,
        "chain-allowed-intermediate",
        Some(extension(CRL_DISTRIBUTION_POINTS, false)),
    );

    let case = "a chain whose intermediate marks CRL distribution points critical";
    let arn = create_ca(&emulator, case, "chain-critical", Kind::Subordinate).await;
    poll_for_status(&emulator, case, &arn, "PENDING_CERTIFICATE").await;
    let csr = published_csr(&emulator, case, &arn).await;
    refused_import(
        &emulator,
        case,
        &arn,
        &rejected.certificate_for(&csr),
        Some(&format!("{}{}", rejected.chain(), root.chain())),
        "MalformedCertificateException",
        MALFORMED_CERTIFICATE_MESSAGE,
    )
    .await;

    // The same path, whose intermediate leaves that extension non-critical, activates the CA.
    accepted_import(
        &emulator,
        case,
        &arn,
        &allowed.certificate_for(&csr),
        Some(&format!("{}{}", allowed.chain(), root.chain())),
    )
    .await;
}
