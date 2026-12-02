// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what `ImportCertificate` does with material whose validity window
//! is placed AGAINST THE CLOCK — relative to the instant the suite runs at rather than in
//! whole calendar years — and over RSA key material beside the elliptic curves.
//!
//! RULE under test: whether `ImportCertificate` admits material is decided by the material
//! the request carries — each body PEM-encoded, the `Certificate` body exactly one X.509
//! certificate with a non-empty issuer, the `PrivateKey` its unencrypted matching key —
//! and by nothing outside the request, so where the serving host's clock falls relative to
//! the certificate's own validity window decides nothing: the same bodies are admitted
//! whenever they are sent, and the window is a fact READ out of the certificate's DER and
//! reported as `NotBefore`/`NotAfter`. What the `CertificateChain` body is still held to is
//! being a PEM encoding of certificates ("the certificate, private key, and certificate
//! chain must be PEM-encoded"), each defect refused with `ValidationException` (HTTP 400)
//! under the fixed sentence naming what the body is, storing nothing.
//!
//! What this suite adds to [`crate::imported_certificate_validity_window`], which places
//! its windows in whole calendar years and mints only elliptic-curve material: a window is
//! placed by the clock, so a row whose window closed a day ago and a row whose window opens
//! tomorrow are both covered however long ago such material was minted; and the reading is
//! the same for an RSA key pair, the family the documented guidelines are usually met with,
//! as for a curve. Its minting is its own for exactly those two reasons — the shared
//! `Blueprint` fixes a window to January 1st of two years and generates only the keys
//! `rcgen`'s own backend mints — while the wire harness (the router, the calls, the paging
//! read) is the shared one every ACM suite uses.
//!
//! Every certificate here is built by `rcgen` and `aws-lc-rs` — something other than the
//! code under test — and every assertion goes through the same router the emulator serves
//! production traffic on.

use aws_lc_rs::encoding::AsDer as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use x509_cert::der::DecodePem;

use crate::certificate_import::{blob, import};
use crate::certificate_lifecycle::{
    call, describe, error_code, error_message, list_all_arns, router, KEY_ALGORITHMS,
};

/// The sentence for a `CertificateChain` that is not a PEM encoding of certificates.
/// Written out here rather than reached from the service, so no assertion is made against
/// the text it is asserting; fixed text in full, carrying nothing of the request.
const CHAIN_NOT_PEM: &str = "The certificate chain is not PEM-encoded or is not valid.";

/// The sentence for a well-formed PEM of another type handed in as the chain.
const CHAIN_WRONG_PEM: &str = "Passed PEM is not a certificate chain.";

/// Whole seconds in one day, for placing a row's window relative to the clock.
const SECONDS_PER_DAY: i64 = 86_400;

/// The key families this suite mints material under: RSA-2048, the family a third-party
/// certificate is usually brought in under, and the two elliptic curves `rcgen`'s own
/// backend generates — so the rule is exercised across key families rather than one.
#[derive(Debug, Clone, Copy)]
enum Key {
    Rsa2048,
    EcP256,
    EcP384,
}

impl Key {
    /// The `KeyAlgorithm` ACM's read projections REPORT a certificate carrying this key
    /// under: the X.509 algorithm descriptor, whose family and parameter are joined by a
    /// hyphen, which is the form recorded against the service — while the enum form the
    /// `Includes.keyTypes` filter is written in is
    /// `smithy_query(query="shape", shape="com.amazonaws.acm#KeyAlgorithm")`'s
    /// (`crate::certificate_lifecycle::KEY_ALGORITHMS`).
    fn reported_key_algorithm(self) -> &'static str {
        match self {
            Self::Rsa2048 => "RSA-2048",
            Self::EcP256 => "EC-prime256v1",
            Self::EcP384 => "EC-secp384r1",
        }
    }

    /// A real key pair of this kind, in the form `rcgen` signs certificates with.
    fn pair(self) -> rcgen::KeyPair {
        match self {
            Self::Rsa2048 => {
                // `rcgen`'s backend generates no RSA key, so the key pair comes from
                // `aws-lc-rs` and is handed to `rcgen` as the PKCS#8 PEM it reads one
                // from.
                let private = aws_lc_rs::rsa::PrivateDecryptingKey::generate(
                    aws_lc_rs::rsa::KeySize::Rsa2048,
                )
                .expect("an RSA-2048 key pair");
                let pkcs8 = private.as_der().expect("the PKCS#8 encoding of the RSA key");
                let pem = x509_cert::der::pem::encode_string(
                    "PRIVATE KEY",
                    x509_cert::der::pem::LineEnding::LF,
                    pkcs8.as_ref(),
                )
                .expect("the PKCS#8 key is PEM-encodable");
                rcgen::KeyPair::from_pkcs8_pem_and_sign_algo(&pem, &rcgen::PKCS_RSA_SHA256)
                    .expect("rcgen reads the RSA key")
            }
            Self::EcP256 => rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
                .expect("a P-256 key pair"),
            Self::EcP384 => rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384)
                .expect("a P-384 key pair"),
        }
    }
}

/// One minted certificate: the two PEM bodies an import carries, beside the window the
/// certificate's own DER ended up carrying — which is what the record must report, read
/// out of the material rather than out of the row that asked for it.
struct Minted {
    certificate: String,
    private_key: String,
    not_before: f64,
    not_after: f64,
}

/// Whole seconds from the UNIX epoch to the instant `days` days from now: how a row
/// places its window relative to the clock the admission rule must NOT read.
fn from_epoch(days: i64) -> std::time::Duration {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the UNIX epoch")
        .as_secs();
    let seconds =
        i64::try_from(now).expect("the clock fits a signed count") + days * SECONDS_PER_DAY;
    std::time::Duration::from_secs(u64::try_from(seconds).expect("an instant after the epoch"))
}

/// An instant as the whole epoch seconds a timestamp member serialises to.
fn epoch_seconds(at: std::time::SystemTime) -> f64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .expect("a validity bound after the epoch")
        .as_secs() as f64
}

/// Mint a real self-signed certificate for `common_name`, carrying a key of `kind`, whose
/// window opens `window.0` days from now and closes `window.1` days from now, asserting
/// `BasicConstraints` ca=true when `authority`.
fn mint(common_name: &str, kind: Key, window: (i64, i64), authority: bool) -> Minted {
    let pair = kind.pair();
    let mut params =
        rcgen::CertificateParams::new(vec![common_name.to_string()]).expect("the parameters");
    let mut subject = rcgen::DistinguishedName::new();
    subject.push(rcgen::DnType::CommonName, common_name);
    params.distinguished_name = subject;
    // The bounds are the epoch plus the whole seconds to the instant each one names, so a
    // row keeps its relation to the clock whenever the suite runs and no calendar
    // arithmetic is written here.
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    params.not_before = epoch + from_epoch(window.0);
    params.not_after = epoch + from_epoch(window.1);
    params.is_ca = if authority {
        rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained)
    } else {
        rcgen::IsCa::ExplicitNoCa
    };
    let certificate = params
        .self_signed(&pair)
        .expect("a self-signed certificate")
        .pem();
    let parsed =
        x509_cert::Certificate::from_pem(&certificate).expect("the minted certificate parses");
    let validity = &parsed.tbs_certificate.validity;
    Minted {
        not_before: epoch_seconds(validity.not_before.to_system_time()),
        not_after: epoch_seconds(validity.not_after.to_system_time()),
        certificate,
        private_key: pair.serialize_pem(),
    }
}

/// The `ImportCertificate` request body for one minted certificate.
fn import_body(minted: &Minted) -> Value {
    json!({
        "Certificate": blob(&minted.certificate),
        "PrivateKey": blob(&minted.private_key),
    })
}

/// Require that `body` is refused with HTTP 400, `ValidationException` and exactly
/// `message`, and that the refusal mints no ARN for the caller to go on with.
async fn refused(router: &MultiServiceRouter, case: &str, body: &Value, message: &str) {
    let (status, response) = call(router, "ImportCertificate", body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the import refused with 400, got {status} {response}"
    );
    let code = error_code(&response);
    assert_eq!(
        code, "ValidationException",
        "case {case:?}: expected ValidationException, got {code:?} in {response}"
    );
    let actual = error_message(&response);
    assert_eq!(
        actual, message,
        "case {case:?}: expected the message {message:?}, got {actual:?}"
    );
    assert!(
        response.get("CertificateArn").is_none(),
        "case {case:?}: a refusal mints no ARN, got {response}"
    );
}

/// `GetCertificate`'s answer for `arn`, requiring success.
async fn get_certificate(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, response) = call(router, "GetCertificate", &json!({ "CertificateArn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCertificate must answer 200, got {status} {response}"
    );
    response
}

/// Every certificate ARN the store holds, read under every `KeyAlgorithm` the model
/// declares — `ListCertificates` reports only RSA_1024 and RSA_2048 certificates unless
/// `keyTypes` names more, and this suite imports under several families.
async fn stored_arns(router: &MultiServiceRouter) -> Vec<String> {
    let mut arns =
        list_all_arns(router, &json!({ "Includes": { "keyTypes": KEY_ALGORITHMS } })).await;
    arns.sort();
    arns
}

/// One row of the window table: what it exercises, the key the material carries, and the
/// window as `(opens, closes)` whole days from the instant the suite runs at.
type WindowRow = (&'static str, Key, (i64, i64));

/// The rows the window table runs over.
///
/// Each window is placed in days from NOW, so a row keeps its relation to the clock
/// whenever the suite runs. They differ along which side of the window the instant falls on
/// (before it, inside it, after it), how far outside it that instant is (a day, a month, a
/// decade), how long the window is (two days, a month, two years) and which key family
/// carries it — so an admission rule that read the clock could not pass the table whichever
/// side it read.
fn window_rows() -> Vec<WindowRow> {
    vec![
        (
            "an RSA-2048 certificate whose window closed a month ago",
            Key::Rsa2048,
            (-400, -30),
        ),
        (
            "a certificate whose window closed yesterday",
            Key::Rsa2048,
            (-3, -1),
        ),
        (
            "a P-256 certificate whose window closed a decade ago",
            Key::EcP256,
            (-4_000, -3_650),
        ),
        (
            "an RSA-2048 certificate whose window opens in a month",
            Key::Rsa2048,
            (30, 400),
        ),
        (
            "a P-384 certificate whose window opens tomorrow",
            Key::EcP384,
            (1, 3),
        ),
        (
            "an RSA-2048 certificate inside a year-long window",
            Key::Rsa2048,
            (-30, 365),
        ),
        (
            "a P-256 certificate inside a two-day window",
            Key::EcP256,
            (-1, 1),
        ),
        (
            "a P-384 certificate inside a window open either side of now",
            Key::EcP384,
            (-400, 400),
        ),
    ]
}

/// RULE: the leaf is admitted on its own material, whatever key family carries it and
/// WHEREVER the serving host's clock falls relative to its window — before it, inside it or
/// after it — and the record reports the window the certificate's own DER carries.
#[tokio::test]
async fn the_import_window_is_reported_and_never_read_against_the_clock() {
    let router = router();
    let mut admitted: Vec<String> = Vec::new();

    for (index, (case, key, window)) in window_rows().into_iter().enumerate() {
        let common_name = format!("row-{index}.clock.import.example.com");
        let minted = mint(&common_name, key, window, false);
        let body = import_body(&minted);

        let arn = import(&router, case, &body).await;
        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["Type"].as_str(),
            Some("IMPORTED"),
            "case {case:?}: an imported certificate is typed IMPORTED, got {detail}"
        );
        assert_eq!(
            detail["DomainName"].as_str(),
            Some(common_name.as_str()),
            "case {case:?}: expected the certificate's own subject name, got {detail}"
        );
        assert_eq!(
            detail["KeyAlgorithm"].as_str(),
            Some(key.reported_key_algorithm()),
            "case {case:?}: expected KeyAlgorithm {:?}, got {detail}",
            key.reported_key_algorithm()
        );
        assert_eq!(
            detail["NotBefore"].as_f64(),
            Some(minted.not_before),
            "case {case:?}: expected NotBefore {} from the certificate's own DER, got {detail}",
            minted.not_before
        );
        assert_eq!(
            detail["NotAfter"].as_f64(),
            Some(minted.not_after),
            "case {case:?}: expected NotAfter {} from the certificate's own DER, got {detail}",
            minted.not_after
        );

        let served = get_certificate(&router, case, &arn).await;
        assert_eq!(
            served["Certificate"].as_str(),
            Some(minted.certificate.as_str()),
            "case {case:?}: expected the imported body back byte for byte, got {served}"
        );

        admitted.push(arn);
    }

    // Every row is its own record: the store holds one certificate per row, under every
    // key type the model declares.
    admitted.sort();
    let listed = stored_arns(&router).await;
    assert_eq!(
        listed, admitted,
        "case {:?}: every admitted import must be stored exactly once, got {listed:?}",
        "every window row above"
    );
}

/// RULE: the CHAIN is held to being a PEM encoding of certificates and to nothing else —
/// each defect refused under its own sentence with nothing stored, while the window a chain
/// member carries is read against no clock either, so a chain of authorities outside their
/// own windows is admitted, served back verbatim, and decides no fact the record reports.
#[tokio::test]
async fn a_chain_is_held_only_to_being_a_pem_encoding_of_certificates() {
    let router = router();

    let leaf_name = "chained.clock.import.example.com";
    let leaf = mint(leaf_name, Key::Rsa2048, (-30, 365), false);
    let closed_authority = mint(
        "closed-authority.clock.import.example.com",
        Key::Rsa2048,
        (-400, -10),
        true,
    );
    let future_authority = mint(
        "future-authority.clock.import.example.com",
        Key::EcP256,
        (10, 400),
        true,
    );
    let open_authority = mint(
        "open-authority.clock.import.example.com",
        Key::EcP384,
        (-200, 200),
        true,
    );

    // Rows differ along which side of its window a member fell on, which position it
    // holds in the body, how many members the body frames, and — for the material
    // defects — what the body is instead of a chain.
    let rows: &[(&str, String, Option<&str>)] = &[
        (
            "a CERTIFICATE block whose content is not base64",
            "-----BEGIN CERTIFICATE-----\nnot-base64!!!\n-----END CERTIFICATE-----\n".to_string(),
            Some(CHAIN_NOT_PEM),
        ),
        (
            "text framing no PEM message at all",
            "not a certificate chain\n".to_string(),
            Some(CHAIN_NOT_PEM),
        ),
        (
            "the leaf's own private key as the chain",
            leaf.private_key.clone(),
            Some(CHAIN_WRONG_PEM),
        ),
        (
            "one authority whose window closed",
            closed_authority.certificate.clone(),
            None,
        ),
        (
            "an authority whose window has not opened",
            future_authority.certificate.clone(),
            None,
        ),
        (
            "a closed authority below an open one",
            format!(
                "{}{}",
                open_authority.certificate, closed_authority.certificate
            ),
            None,
        ),
        (
            "a closed authority above an open one",
            format!(
                "{}{}",
                closed_authority.certificate, open_authority.certificate
            ),
            None,
        ),
        (
            "an authority unrelated to the leaf, inside its window",
            open_authority.certificate.clone(),
            None,
        ),
    ];

    let mut admitted: Vec<String> = Vec::new();
    for (case, chain, refusal) in rows {
        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(chain);

        if let Some(expected) = refusal {
            refused(&router, case, &body, expected).await;
            continue;
        }

        let arn = import(&router, case, &body).await;
        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["Status"].as_str(),
            Some("ISSUED"),
            "case {case:?}: an accepted chain leaves the certificate issued, got {detail}"
        );
        assert_eq!(
            detail["DomainName"].as_str(),
            Some(leaf_name),
            "case {case:?}: the stored certificate must be the leaf, got {detail}"
        );
        // The chain decides no fact the record reports: `Issuer` is the name the LEAF's
        // own DER carries, which for a self-signed leaf is the leaf's own subject.
        assert_eq!(
            detail["Issuer"].as_str(),
            Some(leaf_name),
            "case {case:?}: expected the Issuer read from the leaf's DER, got {detail}"
        );
        assert_eq!(
            detail["NotAfter"].as_f64(),
            Some(leaf.not_after),
            "case {case:?}: expected the LEAF's own NotAfter {}, got {detail}",
            leaf.not_after
        );

        let served = get_certificate(&router, case, &arn).await;
        assert_eq!(
            served["Certificate"].as_str(),
            Some(leaf.certificate.as_str()),
            "case {case:?}: expected the leaf back as imported, got {served}"
        );
        assert_eq!(
            served["CertificateChain"].as_str(),
            Some(chain.as_str()),
            "case {case:?}: expected the chain back as sent, got {served}"
        );

        admitted.push(arn);
    }

    admitted.sort();
    let listed = stored_arns(&router).await;
    assert_eq!(
        listed, admitted,
        "case {:?}: only the admitted chain rows may be stored, got {listed:?}",
        "every chain row above"
    );
}
