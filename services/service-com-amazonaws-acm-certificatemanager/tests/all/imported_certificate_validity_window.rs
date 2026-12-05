// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what an imported certificate's VALIDITY WINDOW decides: whether the
//! material is admitted at all, and — once it is — the pair the record REPORTS, read out of
//! the certificate's own DER.
//!
//! RULE under test: an import is admitted only while the instant the call is served at falls
//! inside the window the material's own DER carries ("the current time must be between the
//! `Not Before` and `Not After` certificate fields"), so material whose window has closed
//! and material whose window has not opened are both refused with `ValidationException`
//! (HTTP 400) under the fixed sentence naming which side of the window the instant fell on,
//! and nothing is stored for them. Material inside its window is admitted and reports that
//! window as `NotBefore`/`NotAfter`, which is where a caller reads how much of it is left.
//! The same bound holds for every member of the chain offered with a certificate.
//!
//! Every certificate here is built by `rcgen` — something other than the code under
//! test — and every call goes through the same router the emulator serves production
//! traffic on, with each admitted import read back through `DescribeCertificate` and
//! `GetCertificate`. The tables span what the rule generalises over: where the window sits
//! relative to the instant a test runs at (closed decades ago, closed more recently, open,
//! not yet opened), how long the window is, the curve of the key carrying it, and — for
//! the chain — which member's window sits where, and in which position.

use serde_json::{json, Value};

use crate::certificate_import::{blob, generate, import, import_body, Authority, Blueprint};
use crate::certificate_lifecycle::{call, describe, error_code, error_message, list_all_arns, router};

/// The sentence for a `PrivateKey` that is well-formed but belongs to another key pair.
/// Written out here rather than imported from the service, so no assertion is made against
/// the template it is asserting.
const KEY_MISMATCH: &str = "Key provided does not match the certificate.";

/// The sentence for a certificate being imported whose own window has CLOSED. Fixed text in
/// full, carrying nothing of the request.
const CERTIFICATE_EXPIRED: &str =
    "The certificate is expired. You can Import a certificate only during its validity period.";

/// The sentence for a certificate being imported whose own window has NOT OPENED yet.
const CERTIFICATE_NOT_YET_VALID: &str = "The certificate is not valid yet. You can Import a \
                                         certificate only during its validity period.";

/// The sentence for a certificate the `CertificateChain` frames whose window has CLOSED.
const CHAIN_CERTIFICATE_EXPIRED: &str = "A certificate in the chain is expired. You can Import \
                                         a certificate only during its validity period.";

/// The sentence for a certificate the `CertificateChain` frames whose window has NOT OPENED.
const CHAIN_CERTIFICATE_NOT_YET_VALID: &str = "A certificate in the chain is not valid yet. You \
                                               can Import a certificate only during its \
                                               validity period.";

/// One row of the window table: what it exercises, the `(not_before, not_after)` years
/// to generate the certificate with, the signature algorithm, the subject common
/// name — which an admitted row's record must report as its `DomainName` — and the sentence
/// the row must be refused under, `None` for a window the serving instant falls inside.
type WindowCase<'a> = (
    &'a str,
    (i32, i32),
    &'static rcgen::SignatureAlgorithm,
    &'a str,
    Option<&'static str>,
);

/// The rows the window table runs over.
///
/// The years are absolute, so each row keeps the same relation to the clock whenever the
/// suite runs: 1998-1999, 2000-2001 and 2015-2016 have closed, 2020-2100 and 2024-2099 are
/// open, and 2990-2999 has not opened. The closed rows differ by up to seventeen years and
/// by curve, and the open rows by window length, so a rule that read neither side of the
/// window against the clock cannot pass the table.
fn window_cases() -> Vec<WindowCase<'static>> {
    vec![
        (
            "a window that closed decades ago",
            (2000, 2001),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "long-closed.import.example.com",
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a window that closed more recently, on another curve",
            (2015, 2016),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "recently-closed.import.example.com",
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a single-year window far in the past",
            (1998, 1999),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "oldest.import.example.com",
            Some(CERTIFICATE_EXPIRED),
        ),
        (
            "a window that has not opened yet",
            (2990, 2999),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "not-yet-open.import.example.com",
            Some(CERTIFICATE_NOT_YET_VALID),
        ),
        (
            "a window open across any instant this runs at",
            (2020, 2100),
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "open.import.example.com",
            None,
        ),
        (
            "a shorter window, open on another curve",
            (2024, 2099),
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "also-open.import.example.com",
            None,
        ),
    ]
}

/// The `ListCertificates` filter every store read here carries: that operation reports
/// RSA_1024 and RSA_2048 certificates unless `Includes` names other key types, and the
/// certificates these tables import are the two elliptic curves their rows generate on.
fn elliptic_curve_certificates() -> Value {
    json!({ "Includes": { "keyTypes": ["EC_prime256v1", "EC_secp384r1"] } })
}

/// Require that `body` is refused with HTTP 400, `ValidationException` and exactly
/// `message`, minting no ARN for the caller to go on with.
async fn refused(
    router: &smithy_server_runtime::MultiServiceRouter,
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

/// RULE: an import is admitted only inside the window its own material carries — a row
/// whose window has closed and a row whose window has not opened are refused under the
/// sentence naming that side and store nothing, and an admitted row reports the window its
/// own DER carries.
#[tokio::test]
async fn an_import_is_admitted_inside_its_own_window_and_reports_it() {
    let router = router();
    let mut admitted: Vec<String> = Vec::new();

    for (case, validity, algorithm, common_name, refusal) in window_cases() {
        let generated = generate(&Blueprint {
            common_name: Some(common_name),
            algorithm,
            validity,
            ..Blueprint::default()
        });
        let body = import_body(&generated);

        if let Some(message) = refusal {
            refused(&router, case, &body, message).await;
            continue;
        }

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

    // ...and exactly the admitted rows are stored, each its own record, nothing left behind
    // by a refused one. The key types are named because `ListCertificates` reports RSA_1024
    // and RSA_2048 certificates unless `Includes` says otherwise, and every certificate here
    // is an elliptic-curve one.
    let listed = list_all_arns(&router, &elliptic_curve_certificates()).await;
    assert_eq!(
        listed.len(),
        admitted.len(),
        "expected exactly the {} admitted import(s) to be stored, got {listed:?}",
        admitted.len()
    );
}

/// RULE: every member of the chain offered with a certificate is held to its own window too,
/// whichever position that member holds in the body — a member outside its window is refused
/// under the chain's own sentence with nothing stored, and a path open throughout is stored
/// and served back as it was sent.
#[tokio::test]
async fn a_chain_member_outside_its_window_is_refused() {
    let router = router();

    // Authorities whose own windows closed before any instant this suite can run at, one
    // that has not opened yet, and two that are open: which member of the chain is
    // outside its window, and where in the body it sits, is what the rows vary. Each
    // issues the leaf it then appears in the chain of, so every row IS that leaf's path.
    let closed_root = Authority::root("closed-root.import.example.com", (2000, 2001));
    let open_root = Authority::root("open-root.import.example.com", (2020, 2100));
    let future_root = Authority::root("future-root.import.example.com", (2990, 2999));
    let closed_intermediate =
        open_root.subordinate("closed-intermediate.import.example.com", (2015, 2016));
    let open_intermediate =
        open_root.subordinate("open-intermediate.import.example.com", (2024, 2099));

    // One row per authority (or path of two) carrying a leaf of its own: the leaf's
    // window is open in every row, so what differs is only which member of the chain is
    // outside its own window and where it sits.
    let rows: Vec<(&str, &Authority, Vec<&Authority>, Option<&str>)> = vec![
        (
            "one certificate whose window has closed",
            &closed_root,
            vec![&closed_root],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "a closed certificate below an open one",
            &closed_intermediate,
            vec![&closed_intermediate, &open_root],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "a certificate whose window has not opened yet",
            &future_root,
            vec![&future_root],
            Some(CHAIN_CERTIFICATE_NOT_YET_VALID),
        ),
        ("one open certificate", &open_root, vec![&open_root], None),
        (
            "two open certificates",
            &open_intermediate,
            vec![&open_intermediate, &open_root],
            None,
        ),
    ];

    let mut admitted = 0usize;
    for (case, issuer, path, refusal) in rows.iter() {
        let leaf = issuer.issues(&Blueprint {
            common_name: Some("chain-leaf.import.example.com"),
            validity: (2020, 2100),
            ..Blueprint::default()
        });
        let chain: String = path.iter().map(|authority| authority.pem.as_str()).collect();
        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(&chain);

        if let Some(message) = refusal {
            refused(&router, case, &body, message).await;
        } else {
            let arn = import(&router, case, &body).await;
            let detail = describe(&router, &arn).await;
            assert_eq!(
                detail["Serial"].as_str(),
                Some(leaf.serial.as_str()),
                "case {case:?}: the stored certificate must still be the leaf, got {detail}"
            );
            // The chain decides no fact the record reports: `Issuer` is the name the LEAF's
            // own DER carries, whatever the authorities above it are.
            assert_eq!(
                detail["Issuer"].as_str(),
                Some(issuer.common_name.as_str()),
                "case {case:?}: expected the Issuer read from the leaf's DER, got {detail}"
            );
            assert_eq!(
                detail["NotAfter"].as_f64(),
                Some(leaf.not_after),
                "case {case:?}: expected the LEAF's own NotAfter {}, got {detail}",
                leaf.not_after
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
            admitted += 1;
        }

        // Exactly the rows admitted so far are stored ([`elliptic_curve_certificates`] for
        // why the key types are named).
        let listed = list_all_arns(&router, &elliptic_curve_certificates()).await;
        assert_eq!(
            listed.len(),
            admitted,
            "case {case:?}: expected the {admitted} admitted chain row(s) so far to be \
             stored, got {listed:?}"
        );
    }
}

/// The one assertion a REFUSED import makes beyond its message: a refusal is the whole
/// answer, so the response carries no `CertificateArn` for the caller to go on with. The
/// refusal here is a defect of the MATERIAL — a private key belonging to another key pair,
/// which the documented guidelines exclude ("you must enter the private key that matches
/// the certificate you are importing") — read, like the window above, out of what the
/// request carried.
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
