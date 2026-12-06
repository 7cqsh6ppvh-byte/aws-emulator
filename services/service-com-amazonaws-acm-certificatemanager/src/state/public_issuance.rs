// SPDX-License-Identifier: CC0-1.0

//! The certificate ACM's OWN authority signs for a request it has validated: the key pair
//! ACM mints for it, the X.509 leaf that certifies that key, and the SERVING material the
//! service presenting the certificate terminates a connection with.
//!
//! A certificate ACM ISSUES exists as real material. "If validation succeeds, the
//! certificate enters status ISSUED" (`CertificateDetail$Status` doc), `GetCertificate`
//! then "retrieves an Amazon-issued certificate and its certificate chain", and
//! `CertificateKeyPairOrigin` `AWS_MANAGED` says of such a certificate that ACM holds the
//! key pair behind it. So from the instant the issuance falls due there is a leaf, a chain
//! and a private key for it — and a resource of another service configured to serve a
//! hostname under that certificate (a load balancer listener, a custom domain name) can
//! only run its handshake if it can reach them.
//!
//! That is what this module adds: the key pair is minted by the REQUEST that creates the
//! certificate ([`mint_amazon_issued_key_pair`], off the request path exactly as a
//! private-CA request's is), the leaf is signed when the issuance falls due
//! ([`Certificate::sign_amazon_issued_material`]) so its validity window is the window
//! the record reports, and the material is published to the ONE shared directory the
//! presenting service reads
//! ([`ComAmazonawsAcmCertificatemanagerState::publish_serving_material`]).
//!
//! WHO signs it is ACM's own authority ([`ISSUER_AMAZON`], the name the record already
//! reports as a public certificate's `Issuer`): one key pair per key FAMILY, minted once
//! per process, so the signature the certificate carries is the `SignatureAlgorithm` the
//! record reports for it ([`signature_algorithm`], `SHA256WITH<family>`) rather than one
//! of another family. Its own certificate is the chain the leaf is sent with.
//!
//! The private half NEVER leaves this process in the clear: it is held on the
//! certificate's record ([`LeafPrivateKey`], which keeps it out of every formatted
//! record), copied into the shared directory for the handshake that needs it, and written
//! to no file and named in no log. The one operation that hands it to a caller is an
//! export, which encrypts it under the caller's own passphrase
//! ([`passphrase_encrypted_pkcs8`]).
//!
//! LOCK ORDER: the publication is made with this service's store held and takes the shared
//! directory under it, which is the order that directory documents
//! ([`certificate_key_material_directory`]).

use std::sync::{Arc, OnceLock};

use ::aws_lc_rs::rand::{SecureRandom, SystemRandom};
use ::service_com_amazonaws_acmpca_acmprivateca::state::encode_pem;

use super::*;

/// PEM label of an unencrypted PKCS#8 private key (RFC 7468 section 10), the framing the
/// key is handed to the certificate generator and the presenting service in.
const PEM_LABEL_PRIVATE_KEY: &str = "PRIVATE KEY";

/// How many bytes of serial number ACM's authority allocates one certificate.
///
/// RFC 5280 section 4.1.2.2 requires a serial unique per issuer and admits up to 20
/// octets; a CA that issues publicly trusted certificates draws it at random, and the CA/
/// Browser Forum baseline requirements put the floor at 64 bits of entropy. Sixteen bytes
/// is comfortably above that floor and inside the ceiling.
const SERIAL_BYTES: usize = 16;

/// Mint the key pair ACM holds for a certificate its OWN authority will issue, for a
/// public request made with `key_algorithm`, and warm the authority that will sign it.
///
/// Called by the handler BEFORE it locks the store and from the blocking pool, exactly as
/// a private-CA request's key pair is minted ([`mint_leaf_material`]): searching for RSA
/// primes is CPU work whose cost the CALLER chooses with `KeyAlgorithm`, so it runs where
/// a long one cannot occupy a runtime worker and holds no lock while it runs. The
/// authority's own pair is minted here for the same reason — the signature made when the
/// issuance falls due is then the only work the store waits for.
///
/// The pair is minted ONCE per request: the public half is what the authority signs into
/// the certificate, so a second pair would not match the certificate already signed.
///
/// `None` for a `KeyAlgorithm` the in-process provider mints no pair for, and for one this
/// module signs no certificate under ([`signing_algorithm_for`]): ACM then holds no
/// material for the certificate, exactly as it holds none for a private request whose CA
/// signed nothing.
#[must_use]
pub fn mint_amazon_issued_key_pair(key_algorithm: &str) -> Option<Arc<LeafKeyPair>> {
    signing_algorithm_for(key_algorithm)?;
    let key_pair = Arc::new(LeafKeyPair::generate(key_algorithm)?);
    // The authority is minted on this thread rather than under the store lock the
    // issuance below is applied with.
    let _warmed = issuing_authority(key_algorithm);
    Some(key_pair)
}

/// The material one issuance of ACM's own authority produced.
struct SignedLeaf {
    /// The PEM-encoded leaf the authority signed.
    certificate_pem: String,
    /// The PEM-encoded certificate of the authority that signed it — "the certificate of
    /// the issuing CA" (`GetCertificate` doc), which is the chain the leaf is sent with.
    certificate_chain_pem: String,
    /// The serial the authority allocated, rendered as ACM reports a serial
    /// ([`serial_number`]).
    serial: String,
}

impl Certificate {
    /// Sign the certificate ACM's own authority issues for this record at `at`, the
    /// instant its issuance fell due, and hold the material it signed.
    ///
    /// Called by the pass that applies the issuance the clock owed
    /// ([`Certificate::materialize_due`]) and with the validity window
    /// [`Certificate::issue`] just opened, so the leaf's own `notBefore`/`notAfter` are the
    /// instants the record reports and its subject and names are the ones the request
    /// asked for: the common name is the certificate's `DomainName` and the DNS subject
    /// alternative names are every name it covers.
    ///
    /// Only a PUBLIC request is signed here: a request naming a `CertificateAuthorityArn`
    /// is signed by THAT authority and its material arrives with it
    /// ([`Certificate::issue_privately`]). A record ACM holds no key pair for — a key
    /// algorithm the provider mints none for — keeps the material it had, which is none:
    /// nothing is reported as issued that no authority signed.
    pub(super) fn sign_amazon_issued_material(&mut self, at: SystemTime) {
        if self.certificate_authority_arn.is_some() {
            return;
        }
        let Some(key_pair) = self.issuance_key_pair.clone() else {
            return;
        };
        let not_after = at + self.issued_validity();
        let Some(signed) = sign_issued_leaf(
            &key_pair,
            &self.domain_name,
            &self.subject_alternative_names,
            (at, not_after),
            self.issued_extended_key_usage_oids(),
        ) else {
            // The record keeps no material it cannot have, and the one path that can
            // reach here — a generator that refused the names or the window — is worth a
            // line so it is diagnosable.
            ::tracing::warn!(
                certificate = %self.arn,
                "the certificate this account requested could not be signed, so no \
                 material is held for it"
            );
            return;
        };
        self.serial = Some(signed.serial);
        self.certificate_body = Some(signed.certificate_pem);
        self.certificate_chain = Some(signed.certificate_chain_pem);
        // The key pair the authority just certified is the one this certificate is served
        // and exported with, so its private half moves onto the record.
        self.private_key = Some(key_pair.private_key().clone());
    }

    /// What this certificate is SERVED from, for the service that PRESENTS it on a
    /// connection, or `None` for a record ACM holds no material of its own for.
    ///
    /// The material ACM holds is the material ACM's own authority or a private CA signed
    /// for a key pair ACM minted; a certificate a client IMPORTED carries the client's own
    /// key, which the import itself records. Only an `ISSUED` certificate has material to
    /// present at all.
    fn serving_material(
        &self,
    ) -> Option<::service_common::acm_certificate_key_material::CertificateKeyMaterial> {
        if self.status != STATUS_ISSUED {
            return None;
        }
        let certificate_pem = self.certificate_body.clone()?;
        let private_key = self.private_key.as_ref()?;
        Some(
            ::service_common::acm_certificate_key_material::CertificateKeyMaterial {
                certificate_pem,
                certificate_chain_pem: self.certificate_chain.clone(),
                private_key_pem: encode_pem(PEM_LABEL_PRIVATE_KEY, private_key.pkcs8_der()),
                domain_names: self.subject_alternative_names.clone(),
            },
        )
    }
}

impl ComAmazonawsAcmCertificatemanagerState {
    /// Publish the serving material of every certificate ACM has issued and holds material
    /// for to the shared directory the presenting service reads
    /// ([`certificate_key_material_directory`]).
    ///
    /// Made by the one pass every handler goes through
    /// ([`Self::materialize_due_in`]), because the issuance it applies is what creates the
    /// material: a certificate that has just reached `ISSUED` is presentable from that
    /// instant on, and the service that terminates a connection under it reads this
    /// directory rather than this store.
    ///
    /// Idempotent: a certificate the directory already holds material for is left as it
    /// is, so the publication neither rewrites a record nor depends on which call made it.
    /// An engine carrying no directory publishes nothing — the material is an aid to the
    /// presenting service, never part of any answer of this one.
    ///
    /// LOCK ORDER: this store is already held by the handler that called in and the
    /// directory is taken under it, the order that directory documents.
    pub(super) fn publish_serving_material<
        Eng: ::std::marker::Send + ::std::marker::Sync + 'static,
    >(
        &self,
        engine: &Eng,
    ) {
        let holders: Vec<&Certificate> = self
            .certificates
            .values()
            .filter(|certificate| {
                certificate.status == STATUS_ISSUED
                    && certificate.certificate_body.is_some()
                    && certificate.private_key.is_some()
            })
            .collect();
        if holders.is_empty() {
            return;
        }
        let Some(directory) = certificate_key_material_directory(engine) else {
            return;
        };
        let mut directory = directory.lock();
        for certificate in holders {
            if directory.material(&certificate.arn).is_some() {
                continue;
            }
            if let Some(material) = certificate.serving_material() {
                directory.record(&certificate.arn, material);
            }
        }
    }
}

/// The leaf ACM's own authority signs for the key pair `key_pair`, covering
/// `domain_names` under the common name `common_name` and valid over `window`, with the
/// Extended Key Usage the certificate's own profile asserts (`extended_key_usage_oids`).
///
/// `None` when there is no authority of this key's family to sign it, when the names or
/// the window cannot be encoded as a certificate's DER demands, or when the signature
/// cannot be made — in each case ACM holds no material rather than material nothing
/// signed.
fn sign_issued_leaf(
    key_pair: &LeafKeyPair,
    common_name: &str,
    domain_names: &[String],
    window: (SystemTime, SystemTime),
    extended_key_usage_oids: &[&str],
) -> Option<SignedLeaf> {
    let authority = issuing_authority(key_pair.key_algorithm())?;
    let subject_key = generator_key_pair(key_pair)?;
    let serial = allocated_serial()?;
    let mut params = ::rcgen::CertificateParams::new(domain_names.to_vec()).ok()?;
    let mut subject = ::rcgen::DistinguishedName::new();
    subject.push(::rcgen::DnType::CommonName, common_name);
    params.distinguished_name = subject;
    params.not_before = offset_date_time(window.0)?;
    params.not_after = offset_date_time(window.1)?;
    params.serial_number = Some(::rcgen::SerialNumber::from(serial.clone()));
    // An end-entity certificate, marked explicitly as no certificate authority: it
    // certifies nothing else.
    params.is_ca = ::rcgen::IsCa::ExplicitNoCa;
    params.key_usages = issued_key_usages();
    params.extended_key_usages = extended_key_usages(extended_key_usage_oids);
    let certificate = params
        .signed_by(&subject_key, &authority.certificate, &authority.key)
        .ok()?;
    Some(SignedLeaf {
        certificate_pem: certificate.pem(),
        certificate_chain_pem: authority.certificate_pem.clone(),
        serial: serial_number(&serial),
    })
}

/// The X.509 Key Usage extension of a certificate ACM issues, as the generator states it:
/// the purposes [`ISSUED_KEY_USAGES`] names, which is what the record reports for every
/// issued certificate.
fn issued_key_usages() -> Vec<::rcgen::KeyUsagePurpose> {
    ISSUED_KEY_USAGES
        .iter()
        .filter_map(|usage| match *usage {
            "DIGITAL_SIGNATURE" => Some(::rcgen::KeyUsagePurpose::DigitalSignature),
            "KEY_ENCIPHERMENT" => Some(::rcgen::KeyUsagePurpose::KeyEncipherment),
            _ => None,
        })
        .collect()
}

/// The key purposes `oids` names, as the generator states them: the two purposes a TLS
/// certificate ACM issues can assert ([`ISSUED_EXTENDED_KEY_USAGE_OIDS`],
/// [`CLIENT_AUTH_ONLY_EXTENDED_KEY_USAGE_OIDS`]), so the extension the certificate carries
/// is the one the record reports for it.
fn extended_key_usages(oids: &[&str]) -> Vec<::rcgen::ExtendedKeyUsagePurpose> {
    oids.iter()
        .filter_map(|oid| match *oid {
            EXTENDED_KEY_USAGE_OID_SERVER_AUTH => {
                Some(::rcgen::ExtendedKeyUsagePurpose::ServerAuth)
            }
            EXTENDED_KEY_USAGE_OID_CLIENT_AUTH => {
                Some(::rcgen::ExtendedKeyUsagePurpose::ClientAuth)
            }
            _ => None,
        })
        .collect()
}

/// A serial number for one issuance: [`SERIAL_BYTES`] random bytes whose leading bit is
/// clear and whose leading byte is non-zero, so the DER integer the certificate carries is
/// exactly these bytes — positive, unpadded and in the form [`serial_number`] renders.
///
/// `None` when the random source fails, which leaves the certificate unsigned rather than
/// signed over a serial that is not random.
fn allocated_serial() -> Option<Vec<u8>> {
    let mut bytes = [0u8; SERIAL_BYTES];
    SystemRandom::new().fill(&mut bytes).ok()?;
    bytes[0] &= 0x7f;
    if bytes[0] == 0 {
        bytes[0] = 1;
    }
    Some(bytes.to_vec())
}

/// The authority ACM signs a certificate of the key family of `key_algorithm` with, minted
/// once per process; `None` for a key algorithm of no family it signs for.
///
/// One authority per FAMILY, because "the algorithm that was used to sign the certificate"
/// is what the record reports ([`signature_algorithm`]) and that value carries the
/// family: a certificate over an RSA key pair is signed by an RSA authority and one over
/// an elliptic-curve pair by an elliptic-curve authority, so the certificate and the record
/// agree. The authority's own key algorithm is the smallest size and the curve ACM issues
/// certificates under, which is what the family's own default
/// ([`DEFAULT_KEY_ALGORITHM`]) names for RSA.
fn issuing_authority(key_algorithm: &str) -> Option<&'static IssuingAuthority> {
    /// The RSA authority.
    static RSA: OnceLock<Option<IssuingAuthority>> = OnceLock::new();
    /// The elliptic-curve authority.
    static ELLIPTIC_CURVE: OnceLock<Option<IssuingAuthority>> = OnceLock::new();
    let (held, authority_key_algorithm) = match key_family(key_algorithm)? {
        "RSA" => (&RSA, DEFAULT_KEY_ALGORITHM),
        _ => (&ELLIPTIC_CURVE, "EC_prime256v1"),
    };
    held.get_or_init(|| IssuingAuthority::mint(authority_key_algorithm))
        .as_ref()
}

/// The key FAMILY of `key_algorithm` — the part before its separator, matched in full, as
/// [`signature_algorithm`] reads it — or `None` for a family this module signs nothing
/// for.
fn key_family(key_algorithm: &str) -> Option<&'static str> {
    match key_algorithm
        .split_once('_')
        .map_or(key_algorithm, |(family, _parameter)| family)
    {
        "RSA" => Some("RSA"),
        "EC" => Some("EC"),
        _ => None,
    }
}

/// ACM's own issuing authority: the key pair it signs with and the certificate that
/// publishes it, which is the chain every certificate it signs is sent with.
struct IssuingAuthority {
    /// The authority's certificate, as the generator holds it for signing.
    certificate: ::rcgen::Certificate,
    /// The key it signs with. SECRET, and reached only to make a signature.
    key: ::rcgen::KeyPair,
    /// Its certificate as a chain carries it.
    certificate_pem: String,
}

impl IssuingAuthority {
    /// Mint one authority with a key pair of `key_algorithm`.
    ///
    /// Its subject is the name ACM reports as the issuer of every certificate it signs
    /// ([`ISSUER_AMAZON`]), so a certificate's issuer field and the `Issuer` the record
    /// reports name one authority. Its own certificate is self-signed — it is a root — and
    /// its validity window is the one Amazon publishes for its root authority
    /// (Amazon Root CA 1, valid from 2015-05-26 to 2038-01-17), which covers every window
    /// a certificate ACM issues can carry.
    ///
    /// `None` when no key pair of that algorithm could be minted or no certificate signed
    /// with it, in which case ACM holds no material for the certificates of that family.
    fn mint(key_algorithm: &str) -> Option<Self> {
        let minted = LeafKeyPair::generate(key_algorithm)?;
        let key = generator_key_pair(&minted)?;
        // An authority is named by its subject rather than by a host it serves, so it
        // carries no subject alternative name.
        let mut params = ::rcgen::CertificateParams::new(Vec::<String>::new()).ok()?;
        let mut subject = ::rcgen::DistinguishedName::new();
        subject.push(::rcgen::DnType::CommonName, ISSUER_AMAZON);
        params.distinguished_name = subject;
        params.not_before = ::rcgen::date_time_ymd(2015, 5, 26);
        params.not_after = ::rcgen::date_time_ymd(2038, 1, 17);
        params.is_ca = ::rcgen::IsCa::Ca(::rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![
            ::rcgen::KeyUsagePurpose::KeyCertSign,
            ::rcgen::KeyUsagePurpose::CrlSign,
            ::rcgen::KeyUsagePurpose::DigitalSignature,
        ];
        let certificate = params.self_signed(&key).ok()?;
        let certificate_pem = certificate.pem();
        Some(Self {
            certificate,
            key,
            certificate_pem,
        })
    }
}

/// `key_pair` as the key the certificate generator signs and certifies with: the same key
/// pair ACM minted, handed over as the PKCS#8 it is held as, so the certificate certifies
/// the key ACM holds rather than one the generator minted for itself.
///
/// `None` for a key algorithm no X.509 signature algorithm here corresponds to, or a key
/// the generator cannot read.
fn generator_key_pair(key_pair: &LeafKeyPair) -> Option<::rcgen::KeyPair> {
    let algorithm = signing_algorithm_for(key_pair.key_algorithm())?;
    let pem = encode_pem(PEM_LABEL_PRIVATE_KEY, key_pair.private_key().pkcs8_der());
    ::rcgen::KeyPair::from_pkcs8_pem_and_sign_algo(&pem, algorithm).ok()
}

/// The X.509 signature algorithm a certificate over a key pair of `key_algorithm` is
/// signed under: SHA-256 with RSASSA-PKCS1-v1_5 for an RSA pair and ECDSA with the digest
/// each curve is paired with for an elliptic-curve one (RFC 5758 section 3.2) — the
/// algorithms the in-process generator makes a signature with.
///
/// `None` for a `KeyAlgorithm` it makes none for: `RSA_1024`, which the provider mints no
/// pair for at all, and `EC_secp521r1`, whose curve this generator signs with no digest.
/// ACM holds no material for a certificate of such an algorithm, exactly as it holds none
/// for a private request whose CA signed nothing.
fn signing_algorithm_for(key_algorithm: &str) -> Option<&'static ::rcgen::SignatureAlgorithm> {
    match key_algorithm {
        "RSA_2048" | "RSA_3072" | "RSA_4096" => Some(&::rcgen::PKCS_RSA_SHA256),
        "EC_prime256v1" => Some(&::rcgen::PKCS_ECDSA_P256_SHA256),
        "EC_secp384r1" => Some(&::rcgen::PKCS_ECDSA_P384_SHA384),
        _ => None,
    }
}

/// `at` as the date-time type the certificate generator takes a validity bound in, at the
/// one-second resolution an X.509 validity period is stated at.
///
/// `None` for an instant outside the range that type represents, which leaves the
/// certificate unsigned.
fn offset_date_time(at: SystemTime) -> Option<::time::OffsetDateTime> {
    let seconds = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since_epoch| i64::try_from(since_epoch.as_secs()).ok())?;
    ::time::OffsetDateTime::from_unix_timestamp(seconds).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names and the window one case signs a leaf over.
    fn window() -> (SystemTime, SystemTime) {
        let not_before = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        (not_before, not_before + CERTIFICATE_VALIDITY)
    }

    /// RULE: the leaf ACM signs is a real certificate for the key pair ACM minted — it
    /// carries that request's common name, every name it covers, the window the record
    /// reports, the serial the record reports and ACM's own authority as its issuer — and
    /// the material it makes up loads as a key a handshake can be run with.
    #[test]
    fn a_signed_leaf_certifies_the_minted_key_for_the_names_and_window_of_the_record() {
        // The rows span the families and sizes material is minted under, and how many
        // names a certificate covers (one, several, a wildcard among them). The larger RSA
        // sizes are left out because the mint cost is the caller's and the FAMILY is what
        // decides the signature.
        let cases: &[(&str, &[&str])] = &[
            ("RSA_2048", &["signed.example.com"]),
            (
                "EC_prime256v1",
                &["signed.example.net", "*.apps.example.net"],
            ),
            ("EC_secp384r1", &["signed.example.org"]),
        ];
        let (not_before, not_after) = window();
        for (key_algorithm, names) in cases {
            let names: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
            let key_pair = mint_amazon_issued_key_pair(key_algorithm)
                .unwrap_or_else(|| panic!("case {key_algorithm}: expected a minted key pair"));
            let signed = sign_issued_leaf(
                &key_pair,
                &names[0],
                &names,
                (not_before, not_after),
                ISSUED_EXTENDED_KEY_USAGE_OIDS,
            )
            .unwrap_or_else(|| panic!("case {key_algorithm}: expected a signed leaf"));

            let parsed = parsed_leaf(key_algorithm, &signed.certificate_pem);
            let reported = serial_number(parsed.tbs_certificate.serial_number.as_bytes());
            assert_eq!(
                reported, signed.serial,
                "case {key_algorithm}: the serial reported must be the certificate's own, \
                 got {reported}"
            );
            let window = (
                parsed.tbs_certificate.validity.not_before.to_system_time(),
                parsed.tbs_certificate.validity.not_after.to_system_time(),
            );
            assert_eq!(
                window,
                (not_before, not_after),
                "case {key_algorithm}: the leaf must carry the window the record reports"
            );
            let subject = parsed.tbs_certificate.subject.to_string();
            assert!(
                subject.contains(&format!("CN={}", names[0])),
                "case {key_algorithm}: expected the common name {:?} in the subject, got \
                 {subject}",
                names[0]
            );
            let issuer = parsed.tbs_certificate.issuer.to_string();
            assert!(
                issuer.contains(&format!("CN={ISSUER_AMAZON}")),
                "case {key_algorithm}: expected {ISSUER_AMAZON} as the issuer, got {issuer}"
            );

            // The material a presenting service reads: it must cover every name the
            // certificate was signed for and load as a key a handshake can be run with.
            let material = ::service_common::acm_certificate_key_material::CertificateKeyMaterial {
                certificate_pem: signed.certificate_pem.clone(),
                certificate_chain_pem: Some(signed.certificate_chain_pem.clone()),
                private_key_pem: encode_pem(
                    PEM_LABEL_PRIVATE_KEY,
                    key_pair.private_key().pkcs8_der(),
                ),
                domain_names: names.clone(),
            };
            for name in &names {
                let covered = material.covers(&name.replace('*', "any"));
                assert!(
                    covered,
                    "case {key_algorithm}: expected the material to cover {name}, got \
                     {covered}"
                );
            }
            assert!(
                ::service_common::acm_certificate_termination::certified_key(&material).is_some(),
                "case {key_algorithm}: the material must load as a key a handshake can be \
                 run with"
            );
        }
    }

    /// The X.509 certificate `pem` frames, parsed by the reader this tree reads a
    /// certificate's DER with.
    fn parsed_leaf(case: &str, pem: &str) -> ::x509_cert::Certificate {
        let der = ::service_com_amazonaws_acmpca_acmprivateca::state::parse_pem_block(
            pem,
            ::service_com_amazonaws_acmpca_acmprivateca::state::PEM_LABEL_CERTIFICATE,
        )
        .unwrap_or_else(|| panic!("case {case}: the leaf must be one PEM certificate block"));
        ::service_com_amazonaws_acmpca_acmprivateca::state::parse_x509_certificate(&der)
            .unwrap_or_else(|| panic!("case {case}: the leaf must parse as X.509"))
    }

    /// RULE: material is minted only for a key algorithm this emulator can both mint a
    /// pair for and sign a certificate with; for any other the certificate issues with no
    /// material rather than with material nothing signed.
    #[test]
    fn an_unsignable_key_algorithm_mints_no_material() {
        // Every `KeyAlgorithm` the model declares (`KEY_ALGORITHM_VALUES` in `ops::types`)
        // plus a value no enum declares, so the table covers the whole member.
        let cases: &[(&str, bool)] = &[
            ("RSA_1024", false),
            ("RSA_2048", true),
            ("EC_prime256v1", true),
            ("EC_secp384r1", true),
            ("EC_secp521r1", false),
            ("SM2", false),
            ("", false),
        ];
        for (key_algorithm, minted) in cases {
            let held = mint_amazon_issued_key_pair(key_algorithm).is_some();
            assert_eq!(
                held, *minted,
                "case {key_algorithm:?}: expected material minted {minted}, got {held}"
            );
        }
    }
}
