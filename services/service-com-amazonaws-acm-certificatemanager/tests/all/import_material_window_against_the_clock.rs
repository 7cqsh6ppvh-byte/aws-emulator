// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what `ImportCertificate` does with material whose validity window
//! is placed AGAINST THE CLOCK — relative to the instant the suite runs at rather than in
//! whole calendar years — and over RSA key material beside the elliptic curves.
//!
//! RULE under test: an import is admitted only while the serving instant falls INSIDE the
//! window the material's own DER carries ("the current time must be between the Not Before
//! and Not After certificate fields"), and the window is then reported as
//! `NotBefore`/`NotAfter` for the caller to judge how much of it is left. Material the
//! instant falls outside — a window that has closed, and one that has not opened yet — is
//! refused with `ValidationException` (HTTP 400) under the fixed sentence naming which side
//! of the window it fell on, storing nothing. What the `CertificateChain` body is held to is
//! being a PEM encoding of certificates ("the certificate, private key, and certificate
//! chain must be PEM-encoded") whose members the same bound holds for — each defect under
//! its own fixed sentence — while the path those certificates describe is material served
//! back beside the certificate rather than a bound on the import.
//!
//! What this suite adds to [`crate::imported_certificate_validity_window`], which places its
//! windows in whole calendar years and mints only elliptic-curve material: a window is placed
//! by the clock, so a row whose window closed an hour ago and a row whose window opens
//! tomorrow are both covered however long ago such material was minted; and the reading is
//! the same for an RSA key pair, the family the documented guidelines are usually met with,
//! as for a curve. [`crate::import_certificate_validity_period`] carries the same bound onto
//! the REIMPORT path and over the position a chain member holds.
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
pub(crate) const CHAIN_NOT_PEM: &str = "The certificate chain is not PEM-encoded or is not valid.";

/// The sentence for a well-formed PEM of another type handed in as the chain.
pub(crate) const CHAIN_WRONG_PEM: &str = "Passed PEM is not a certificate chain.";

/// The sentence for a certificate being imported whose own window has CLOSED.
pub(crate) const CERTIFICATE_EXPIRED: &str =
    "The certificate is expired. You can Import a certificate only during its validity period.";

/// The sentence for a certificate being imported whose own window has NOT OPENED yet.
pub(crate) const CERTIFICATE_NOT_YET_VALID: &str = "The certificate is not valid yet. You can \
                                                    Import a certificate only during its \
                                                    validity period.";

/// The sentence for a certificate the `CertificateChain` frames whose window has CLOSED.
pub(crate) const CHAIN_CERTIFICATE_EXPIRED: &str = "A certificate in the chain is expired. You \
                                                    can Import a certificate only during its \
                                                    validity period.";

/// The sentence for a certificate the `CertificateChain` frames whose window has NOT OPENED.
pub(crate) const CHAIN_CERTIFICATE_NOT_YET_VALID: &str = "A certificate in the chain is not \
                                                          valid yet. You can Import a \
                                                          certificate only during its validity \
                                                          period.";

/// Whole seconds in one hour, for placing a row's window close to the clock.
pub(crate) const HOUR: i64 = 3_600;

/// Whole seconds in one day.
pub(crate) const DAY: i64 = 24 * HOUR;

/// The key families this suite mints material under: RSA-2048, the family a third-party
/// certificate is usually brought in under, and the two elliptic curves `rcgen`'s own
/// backend generates — so the rule is exercised across key families rather than one.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Key {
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
/// certificate's own DER ended up carrying — which is what a record admitted for it must
/// report, read out of the material rather than out of the row that asked for it.
pub(crate) struct Minted {
    pub(crate) certificate: String,
    pub(crate) private_key: String,
    pub(crate) not_before: f64,
    pub(crate) not_after: f64,
    /// The `rcgen` objects a certificate ISSUED by this one is signed with, for a row that
    /// needs a real chain of trust rather than a self-signed certificate.
    issuer: Option<Box<Issuer>>,
}

/// What signs a certificate an authority ISSUES: the authority's own certificate and key,
/// as `rcgen` hands them back.
struct Issuer {
    certificate: rcgen::Certificate,
    key: rcgen::KeyPair,
}

/// Whole seconds from the UNIX epoch to the instant `seconds` seconds from now: how a row
/// places its window relative to the clock the admission rule reads it against.
fn from_now(seconds: i64) -> std::time::Duration {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the UNIX epoch")
        .as_secs();
    let placed = i64::try_from(now).expect("the clock fits a signed count") + seconds;
    std::time::Duration::from_secs(u64::try_from(placed).expect("an instant after the epoch"))
}

/// An instant as the whole epoch seconds a timestamp member serialises to.
fn epoch_seconds(at: std::time::SystemTime) -> f64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .expect("a validity bound after the epoch")
        .as_secs() as f64
}

/// The `CertificateParams` for `common_name`, whose window opens `window.0` seconds from now
/// and closes `window.1` seconds from now, asserting `BasicConstraints` ca=true when
/// `authority`.
fn params(common_name: &str, window: (i64, i64), authority: bool) -> rcgen::CertificateParams {
    let mut params =
        rcgen::CertificateParams::new(vec![common_name.to_string()]).expect("the parameters");
    let mut subject = rcgen::DistinguishedName::new();
    subject.push(rcgen::DnType::CommonName, common_name);
    params.distinguished_name = subject;
    // The bounds are the epoch plus the whole seconds to the instant each one names, so a
    // row keeps its relation to the clock whenever the suite runs and no calendar
    // arithmetic is written here.
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    params.not_before = epoch + from_now(window.0);
    params.not_after = epoch + from_now(window.1);
    params.is_ca = if authority {
        rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained)
    } else {
        rcgen::IsCa::ExplicitNoCa
    };
    params
}

/// One minted certificate from `certificate` and the key it belongs to. An authority keeps
/// both, so a certificate it ISSUES can be signed with them.
fn minted(certificate: rcgen::Certificate, key: rcgen::KeyPair, authority: bool) -> Minted {
    let pem = certificate.pem();
    let private_key = key.serialize_pem();
    let parsed = x509_cert::Certificate::from_pem(&pem).expect("the minted certificate parses");
    let validity = &parsed.tbs_certificate.validity;
    Minted {
        not_before: epoch_seconds(validity.not_before.to_system_time()),
        not_after: epoch_seconds(validity.not_after.to_system_time()),
        certificate: pem,
        private_key,
        issuer: authority.then(move || Box::new(Issuer { certificate, key })),
    }
}

/// Mint a real self-signed certificate for `common_name`, carrying a key of `kind`, whose
/// window opens `window.0` seconds from now and closes `window.1` seconds from now,
/// asserting `BasicConstraints` ca=true when `authority`.
pub(crate) fn mint(
    common_name: &str,
    kind: Key,
    window: (i64, i64),
    authority: bool,
) -> Minted {
    let pair = kind.pair();
    let certificate = params(common_name, window, authority)
        .self_signed(&pair)
        .expect("a self-signed certificate");
    minted(certificate, pair, authority)
}

/// Mint a real certificate for `common_name` ISSUED by `issuer`, so the certificate's own
/// DER names that authority and a chain for it has to lead with the authority's
/// certificate.
pub(crate) fn mint_issued_by(
    issuer: &Minted,
    common_name: &str,
    kind: Key,
    window: (i64, i64),
    authority: bool,
) -> Minted {
    let signer = issuer
        .issuer
        .as_ref()
        .expect("an issuing certificate was minted as an authority");
    let pair = kind.pair();
    let certificate = params(common_name, window, authority)
        .signed_by(&pair, &signer.certificate, &signer.key)
        .expect("a certificate the authority signed");
    minted(certificate, pair, authority)
}

/// The `ImportCertificate` request body for one minted certificate.
pub(crate) fn import_body(minted: &Minted) -> Value {
    json!({
        "Certificate": blob(&minted.certificate),
        "PrivateKey": blob(&minted.private_key),
    })
}

/// Require that `body` is refused with HTTP 400, `ValidationException` and exactly
/// `message`, and that the refusal mints no ARN for the caller to go on with.
pub(crate) async fn refused(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
    message: &str,
) {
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
pub(crate) async fn stored_arns(router: &MultiServiceRouter) -> Vec<String> {
    let mut arns =
        list_all_arns(router, &json!({ "Includes": { "keyTypes": KEY_ALGORITHMS } })).await;
    arns.sort();
    arns
}

/// One row of the window table: what it exercises, the key the material carries, the window
/// as `(opens, closes)` whole seconds from the instant the suite runs at, and the sentence
/// the row must be refused under — `None` for a window the serving instant falls inside.
type WindowRow = (&'static str, Key, (i64, i64), Option<&'static str>);

/// The rows the window table runs over.
///
/// Each window is placed in seconds from NOW, so a row keeps its relation to the clock
/// whenever the suite runs. They differ along which side of the window the instant falls on
/// (before it, inside it, after it), how far outside it that instant is (an hour, a day, a
/// month, a decade), how long the window is (two days, a month, two years) and which key
/// family carries it — so a rule that read neither side of the window against the clock
/// could not pass the table. Every margin is an hour or more, so no row's verdict turns on
/// how fast the host runs.
fn window_rows() -> Vec<WindowRow> {
    vec![
        (
            "an RSA-2048 certificate whose window closed a month ago",
            Key::Rsa2048,
            (-400 * DAY, -30 * DAY),
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a certificate whose window closed yesterday",
            Key::Rsa2048,
            (-3 * DAY, -DAY),
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a certificate whose window closed an hour ago",
            Key::EcP384,
            (-30 * DAY, -HOUR),
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a P-256 certificate whose window closed a decade ago",
            Key::EcP256,
            (-4_000 * DAY, -3_650 * DAY),
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "an RSA-2048 certificate whose window opens in a month",
            Key::Rsa2048,
            (30 * DAY, 400 * DAY),
            Some(CERTIFICATE_NOT_YET_VALID),
        ),
        (
            "a P-384 certificate whose window opens tomorrow",
            Key::EcP384,
            (DAY, 3 * DAY),
            Some(CERTIFICATE_NOT_YET_VALID),
        ),
        (
            "a certificate whose window opens in an hour",
            Key::EcP256,
            (HOUR, 30 * DAY),
            Some(CERTIFICATE_NOT_YET_VALID),
        ),
        (
            "an RSA-2048 certificate inside a year-long window",
            Key::Rsa2048,
            (-30 * DAY, 365 * DAY),
            None,
        ),
        (
            "a P-256 certificate inside a two-day window",
            Key::EcP256,
            (-DAY, DAY),
            None,
        ),
        (
            "a P-384 certificate inside a window open either side of now",
            Key::EcP384,
            (-400 * DAY, 400 * DAY),
            None,
        ),
    ]
}

/// RULE: where the serving instant falls relative to the certificate's own window decides
/// the import — inside it the material is admitted, whatever key family carries it, and the
/// record reports the window its DER carries; outside it, on either side, the material is
/// refused under the sentence naming that side and nothing is stored.
#[tokio::test]
async fn a_window_placed_against_the_clock_decides_the_import() {
    let router = router();
    let mut admitted: Vec<String> = Vec::new();

    for (index, (case, key, window, refusal)) in window_rows().into_iter().enumerate() {
        let common_name = format!("row-{index}.clock.import.example.com");
        let minted = mint(&common_name, key, window, false);
        let body = import_body(&minted);

        if let Some(message) = refusal {
            refused(&router, case, &body, message).await;
            continue;
        }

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

    // Exactly the admitted rows are stored, each its own record, under every key type the
    // model declares — a refused row leaves nothing behind.
    admitted.sort();
    let listed = stored_arns(&router).await;
    assert_eq!(
        listed, admitted,
        "case {:?}: exactly the admitted imports must be stored, got {listed:?}",
        "every window row above"
    );
}

/// RULE: the CHAIN is held to being a PEM encoding of certificates and to carrying members
/// the serving instant falls inside the window of — each defect refused under its own
/// sentence with nothing stored — while the path its members describe is material stored and
/// served back as it was sent, deciding no fact the record reports.
#[tokio::test]
async fn a_chain_is_held_to_its_encoding_and_its_members_windows() {
    let router = router();

    // The subject common names of the authorities below, which are therefore the `Issuer`
    // the record must report for every leaf each of them issues.
    const CLOSED_AUTHORITY: &str = "closed-authority.clock.import.example.com";
    const FUTURE_AUTHORITY: &str = "future-authority.clock.import.example.com";
    const OPEN_AUTHORITY: &str = "open-authority.clock.import.example.com";
    const INTERMEDIATE_AUTHORITY: &str = "intermediate.clock.import.example.com";

    // Authorities whose own windows closed, one that has not opened, and one that is
    // open — each with a leaf of its own, so a row carrying that authority as the chain
    // really is that leaf's path.
    let closed_authority = mint(CLOSED_AUTHORITY, Key::Rsa2048, (-400 * DAY, -10 * DAY), true);
    let future_authority = mint(FUTURE_AUTHORITY, Key::EcP256, (10 * DAY, 400 * DAY), true);
    let open_authority = mint(OPEN_AUTHORITY, Key::EcP384, (-200 * DAY, 200 * DAY), true);
    let intermediate = mint_issued_by(
        &open_authority,
        INTERMEDIATE_AUTHORITY,
        Key::EcP256,
        (-100 * DAY, 100 * DAY),
        true,
    );
    let stranger = mint(
        "stranger.clock.import.example.com",
        Key::EcP256,
        (-200 * DAY, 200 * DAY),
        true,
    );

    // The leaf each row imports, and the chain it offers with it. Every leaf's own window is
    // open, so each row is about the chain alone. A row's leaf is issued by the authority its
    // chain leads with, except where the row is about a chain that is NOT the leaf's path.
    let leaf_of_closed = mint_issued_by(
        &closed_authority,
        "closed-issued.clock.import.example.com",
        Key::Rsa2048,
        (-30 * DAY, 365 * DAY),
        false,
    );
    let leaf_of_future = mint_issued_by(
        &future_authority,
        "future-issued.clock.import.example.com",
        Key::EcP256,
        (-30 * DAY, 365 * DAY),
        false,
    );
    let leaf_of_intermediate = mint_issued_by(
        &intermediate,
        "deep-issued.clock.import.example.com",
        Key::EcP384,
        (-30 * DAY, 365 * DAY),
        false,
    );

    // Rows differ along what the body is: a defective PEM, a real path whose immediate
    // issuer's own window has closed or has not opened, a chain that is not this
    // certificate's path at all, and a real path two links deep that is open throughout. The
    // last element is the name the record's `Issuer` must carry for an admitted row — the
    // authority that issued the LEAF, whatever the chain offered with it.
    let rows: Vec<(&str, &Minted, String, Option<String>, &str)> = vec![
        (
            "a CERTIFICATE block whose content is not base64",
            &leaf_of_closed,
            "-----BEGIN CERTIFICATE-----\nnot-base64!!!\n-----END CERTIFICATE-----\n".to_string(),
            Some(CHAIN_NOT_PEM.to_string()),
            CLOSED_AUTHORITY,
        ),
        (
            "text framing no PEM message at all",
            &leaf_of_closed,
            "not a certificate chain\n".to_string(),
            Some(CHAIN_NOT_PEM.to_string()),
            CLOSED_AUTHORITY,
        ),
        (
            "the leaf's own private key as the chain",
            &leaf_of_closed,
            leaf_of_closed.private_key.clone(),
            Some(CHAIN_WRONG_PEM.to_string()),
            CLOSED_AUTHORITY,
        ),
        (
            "an authority that issued the leaf nothing",
            &leaf_of_intermediate,
            stranger.certificate.clone(),
            None,
            INTERMEDIATE_AUTHORITY,
        ),
        (
            "the path two links deep, in the wrong order",
            &leaf_of_intermediate,
            format!("{}{}", open_authority.certificate, intermediate.certificate),
            None,
            INTERMEDIATE_AUTHORITY,
        ),
        (
            "the path two links deep with the root left out",
            &leaf_of_intermediate,
            format!("{}{}", intermediate.certificate, stranger.certificate),
            None,
            INTERMEDIATE_AUTHORITY,
        ),
        (
            "an issuing authority whose own window closed",
            &leaf_of_closed,
            closed_authority.certificate.clone(),
            Some(CHAIN_CERTIFICATE_EXPIRED.to_string()),
            CLOSED_AUTHORITY,
        ),
        (
            "an issuing authority whose window has not opened",
            &leaf_of_future,
            future_authority.certificate.clone(),
            Some(CHAIN_CERTIFICATE_NOT_YET_VALID.to_string()),
            FUTURE_AUTHORITY,
        ),
        (
            "a path two links deep, immediate issuer first",
            &leaf_of_intermediate,
            format!("{}{}", intermediate.certificate, open_authority.certificate),
            None,
            INTERMEDIATE_AUTHORITY,
        ),
    ];

    let mut admitted: Vec<String> = Vec::new();
    for (case, leaf, chain, refusal, issuer) in &rows {
        let mut body = import_body(leaf);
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
        // The chain decides no fact the record reports: `Issuer` is the authority the
        // LEAF's own DER names, and `NotAfter` the leaf's own bound, whatever the chain
        // offered with it carries.
        assert_eq!(
            detail["Issuer"].as_str(),
            Some(*issuer),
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
