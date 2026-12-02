// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what an imported certificate's VALIDITY WINDOW decides: the
//! bounds the record reports — and NOT whether the import is admitted.
//!
//! RULE under test: whether `ImportCertificate` admits material is decided by the material
//! the request carries — each body PEM-encoded, the `Certificate` body exactly one X.509
//! certificate with a non-empty issuer, the `PrivateKey` its unencrypted matching key —
//! and by nothing outside the request, so the instant the call is served at decides
//! nothing. The window of an imported certificate is read out of its DER and reported on
//! the record as `NotBefore`/`NotAfter`, which is where a caller reads how much of it is
//! left; a window that closed before the call, and one that opens after it, are reported
//! the same way. The chain is held to being a PEM encoding of certificates and to nothing
//! else, so a chain member's own window is no bound on the import either, and a refusal of
//! the material — a private key that is not this certificate's — is the whole answer and
//! mints no ARN.
//!
//! Every certificate here is built by `rcgen` — something other than the code under
//! test — and every call goes through the same router the emulator serves production
//! traffic on, with each import read back through `DescribeCertificate` and
//! `GetCertificate`. The tables span what the rule generalises over: where the window sits
//! relative to the instant a test runs at (closed decades ago, closed more recently, open,
//! not yet opened), how long the window is, the curve of the key carrying it, and — for
//! the chain — which member is outside its own window and in which position.

use serde_json::{json, Value};

use crate::certificate_import::{blob, generate, import, import_body, Blueprint};
use crate::certificate_lifecycle::{call, describe, error_code, error_message, list_all_arns, router};

/// The sentence for a `PrivateKey` that is well-formed but belongs to another key pair.
/// Written out here rather than imported from the service, so no assertion is made against
/// the template it is asserting.
const KEY_MISMATCH: &str = "Key provided does not match the certificate.";

/// One row of the window table: what it exercises, the `(not_before, not_after)` years
/// to generate the certificate with, the signature algorithm, and the subject common
/// name — which the row's record must report as its `DomainName`.
type WindowCase<'a> = (
    &'a str,
    (i32, i32),
    &'static rcgen::SignatureAlgorithm,
    &'a str,
);

/// The rows the window table runs over.
///
/// The years are absolute, so each row keeps the same relation to the clock whenever the
/// suite runs: 1998-1999, 2000-2001 and 2015-2016 have closed, 2020-2100 and 2024-2099 are
/// open, and 2990-2999 has not opened. The closed rows differ by up to seventeen years and
/// by curve, and the open rows by window length, so a rule that admitted one relation to
/// the clock rather than another cannot pass the table.
fn window_cases() -> Vec<WindowCase<'static>> {
    vec![
        (
            "a window that closed decades ago",
            (2000, 2001),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "long-closed.import.example.com",
        ),
        (
            "a window that closed more recently, on another curve",
            (2015, 2016),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "recently-closed.import.example.com",
        ),
        (
            "a single-year window far in the past",
            (1998, 1999),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "oldest.import.example.com",
        ),
        (
            "a window that has not opened yet",
            (2990, 2999),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "not-yet-open.import.example.com",
        ),
        (
            "a window open across any instant this runs at",
            (2020, 2100),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "open.import.example.com",
        ),
        (
            "a shorter window, open on another curve",
            (2024, 2099),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "also-open.import.example.com",
        ),
    ]
}

/// The `ListCertificates` filter every store read here carries: that operation reports
/// RSA_1024 and RSA_2048 certificates unless `Includes` names other key types, and the
/// certificates these tables import are the two elliptic curves their rows generate on.
fn elliptic_curve_certificates() -> Value {
    json!({ "Includes": { "keyTypes": ["EC_prime256v1", "EC_secp384r1"] } })
}

/// RULE: an import is admitted on its own material wherever its window sits relative to
/// the instant of the call, and the record reports that window.
#[tokio::test]
async fn an_import_reports_its_own_window_wherever_the_window_sits() {
    let router = router();
    let mut admitted: Vec<String> = Vec::new();

    for (case, validity, algorithm, common_name) in window_cases() {
        let generated = generate(&Blueprint {
            common_name: Some(common_name),
            algorithm,
            validity,
            ..Blueprint::default()
        });
        let body = import_body(&generated);

        // The import itself: the material answers 200 with the ARN its record is stored
        // under.
        let arn = import(&router, case, &body).await;

        // And the record reports the certificate's own bounds, read out of its DER —
        // which is what a client inspects the window through.
        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["NotBefore"].as_f64(),
            Some(generated.not_before),
            "case {case:?}: expected NotBefore {} from the certificate's own DER, got {detail}",
            generated.not_before
        );
        assert_eq!(
            detail["NotAfter"].as_f64(),
            Some(generated.not_after),
            "case {case:?}: expected NotAfter {} from the certificate's own DER, got {detail}",
            generated.not_after
        );
        assert_eq!(
            detail["Serial"].as_str(),
            Some(generated.serial.as_str()),
            "case {case:?}: expected the imported certificate's own serial, got {detail}"
        );
        assert_eq!(
            detail["DomainName"].as_str(),
            Some(common_name),
            "case {case:?}: expected the certificate's own subject name, got {detail}"
        );
        assert_eq!(
            detail["Type"].as_str(),
            Some("IMPORTED"),
            "case {case:?}: an imported certificate is typed IMPORTED, got {detail}"
        );

        // The material itself is held, so the bodies the import carried are served back.
        let (status, served) = call(
            &router,
            "GetCertificate",
            &json!({ "CertificateArn": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetCertificate must answer 200, got {status} {served}"
        );
        assert_eq!(
            served["Certificate"].as_str(),
            Some(generated.certificate.as_str()),
            "case {case:?}: expected the imported body back byte for byte, got {served}"
        );

        admitted.push(arn);
    }

    // ...and each row is its own record: the store holds one certificate per row. The key
    // types are named because `ListCertificates` reports RSA_1024 and RSA_2048
    // certificates unless `Includes` says otherwise, and every certificate here is an
    // elliptic-curve one.
    let listed = list_all_arns(&router, &elliptic_curve_certificates()).await;
    assert_eq!(
        listed.len(),
        admitted.len(),
        "expected all {} import(s) to be stored, got {listed:?}",
        admitted.len()
    );
}

/// RULE: the same reading covers the CHAIN — a member's own window is no bound on the
/// import, whichever position it holds in the body, and every chain that IS a PEM encoding
/// of certificates is stored and served back as it was sent.
#[tokio::test]
async fn a_chain_member_window_is_no_bound_on_the_import() {
    let router = router();

    let leaf = generate(&Blueprint {
        common_name: Some("chain-leaf.import.example.com"),
        ..Blueprint::default()
    });
    // Authorities whose own windows closed before any instant this suite can run at, one
    // that has not opened yet, and two that are open: which member of the chain is
    // outside its window, and where in the body it sits, is what the rows vary.
    let closed_root = generate(&Blueprint {
        common_name: Some("closed-root.import.example.com"),
        validity: (2000, 2001),
        ..Blueprint::default()
    });
    let open_root = generate(&Blueprint {
        common_name: Some("open-root.import.example.com"),
        validity: (2020, 2100),
        ..Blueprint::default()
    });
    let open_intermediate = generate(&Blueprint {
        common_name: Some("open-intermediate.import.example.com"),
        validity: (2024, 2099),
        ..Blueprint::default()
    });
    let future_root = generate(&Blueprint {
        common_name: Some("future-root.import.example.com"),
        validity: (2990, 2999),
        ..Blueprint::default()
    });

    let chains: &[(&str, String)] = &[
        (
            "one certificate whose window has closed",
            closed_root.certificate.clone(),
        ),
        (
            "a closed certificate below an open one",
            format!("{}{}", open_root.certificate, closed_root.certificate),
        ),
        (
            "a closed certificate above an open one",
            format!("{}{}", closed_root.certificate, open_root.certificate),
        ),
        (
            "a certificate whose window has not opened yet",
            future_root.certificate.clone(),
        ),
        ("one open certificate", open_root.certificate.clone()),
        (
            "two open certificates",
            format!(
                "{}{}",
                open_intermediate.certificate, open_root.certificate
            ),
        ),
    ];

    for (case, chain) in chains {
        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(chain);

        let arn = import(&router, case, &body).await;
        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["Serial"].as_str(),
            Some(leaf.serial.as_str()),
            "case {case:?}: the stored certificate must still be the leaf, got {detail}"
        );

        let (status, served) = call(
            &router,
            "GetCertificate",
            &json!({ "CertificateArn": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetCertificate must answer 200, got {status} {served}"
        );
        assert_eq!(
            served["CertificateChain"].as_str(),
            Some(chain.as_str()),
            "case {case:?}: expected the chain back as sent, got {served}"
        );
    }

    // Every chain row stored its own record ([`elliptic_curve_certificates`] for why the
    // key types are named).
    let listed = list_all_arns(&router, &elliptic_curve_certificates()).await;
    assert_eq!(
        listed.len(),
        chains.len(),
        "expected all {} chain row(s) to be stored, got {listed:?}",
        chains.len()
    );
}

/// The one assertion a REFUSED import makes beyond its message: a refusal is the whole
/// answer, so the response carries no `CertificateArn` for the caller to go on with. The
/// refusal is a defect of the MATERIAL — a private key belonging to another key pair, which
/// the documented guidelines exclude ("you must enter the private key that matches the
/// certificate you are importing") — since where the clock falls relative to a window is no
/// defect of the material at all.
#[tokio::test]
async fn a_refused_import_answers_no_certificate_arn() {
    let router = router();
    let case = "a private key belonging to another key pair";
    let certificate = generate(&Blueprint {
        common_name: Some("no-arn.import.example.com"),
        ..Blueprint::default()
    });
    let other = generate(&Blueprint {
        common_name: Some("other.import.example.com"),
        ..Blueprint::default()
    });
    let mut body = import_body(&certificate);
    body["PrivateKey"] = blob(&other.private_key);

    let (status, response): (u16, Value) = call(&router, "ImportCertificate", &body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {response}"
    );
    assert_eq!(
        error_message(&response),
        KEY_MISMATCH,
        "case {case:?}: expected the message {KEY_MISMATCH:?}, got {}",
        error_message(&response)
    );
    assert!(
        response.get("CertificateArn").is_none(),
        "case {case:?}: a refusal mints no ARN, got {response}"
    );
}
