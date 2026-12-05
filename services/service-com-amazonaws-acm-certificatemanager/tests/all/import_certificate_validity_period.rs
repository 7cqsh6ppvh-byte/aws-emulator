// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALIDITY PERIOD an `ImportCertificate` call is held to.
//!
//! RULE under test: ACM admits imported material only while the instant the call is served
//! at falls inside the validity window the material's own DER carries — "the current time
//! must be between the `Not Before` and `Not After` certificate fields" (`ImportCertificate`
//! documentation) — and that bound is read over the certificate being imported and over
//! every certificate the `CertificateChain` body frames alike. Material outside its window
//! is refused with `ValidationException` (HTTP 400) under the fixed sentence naming whose
//! window it is and which side of it the instant fell on, and the store is left exactly as
//! it was.
//!
//! What this suite pins beyond the window table of
//! [`crate::import_material_window_against_the_clock`]:
//!
//! 1. the bound holds on the REIMPORT path as well — the call that names `CertificateArn` to
//!    "replace a previously imported certificate" — and a refused reimport leaves the record
//!    stored under that ARN untouched, while material inside its window still replaces it;
//! 2. a chain member outside its own window is refused whatever POSITION it holds in the
//!    body, from the immediate issuer up to the root of a path three links deep.
//!
//! Every certificate here is minted by `rcgen` and `aws-lc-rs` — something other than the
//! code under test — with its window placed in whole hours and days from the instant the
//! suite runs at, and every call goes through the same router the emulator serves production
//! traffic on, read back through `DescribeCertificate` and `GetCertificate`.

use serde_json::{json, Value};

use crate::certificate_import::{blob, import};
use crate::certificate_lifecycle::{call, describe, router};
use crate::import_material_window_against_the_clock::{
    import_body, mint, mint_issued_by, refused, stored_arns, Key, Minted,
    CERTIFICATE_EXPIRED, CERTIFICATE_NOT_YET_VALID, CHAIN_CERTIFICATE_EXPIRED,
    CHAIN_CERTIFICATE_NOT_YET_VALID, DAY, HOUR,
};

/// A window the serving instant falls well inside, whenever the suite runs.
const OPEN: (i64, i64) = (-200 * DAY, 200 * DAY);

/// A window that closed before the suite could start — by an hour at the very least, so no
/// row's verdict turns on how fast the host runs.
const CLOSED: (i64, i64) = (-200 * DAY, -HOUR);

/// A window that has not opened yet, by an hour at the very least.
const NOT_YET_OPEN: (i64, i64) = (HOUR, 200 * DAY);

/// The pair `DescribeCertificate` reports a record's window and serial as: what a refused
/// reimport may not change about the certificate stored under the ARN it named.
async fn stored_facts(
    router: &smithy_server_runtime::MultiServiceRouter,
    arn: &str,
) -> (Option<f64>, Option<f64>, Option<String>) {
    let detail = describe(router, arn).await;
    (
        detail["NotBefore"].as_f64(),
        detail["NotAfter"].as_f64(),
        detail["Serial"].as_str().map(str::to_string),
    )
}

/// The `ImportCertificate` body for `material`, naming `arn` as the imported certificate to
/// replace and carrying `chain` when the row offers one.
fn reimport_body(material: &Minted, arn: &str, chain: Option<&str>) -> Value {
    let mut body = import_body(material);
    body["CertificateArn"] = json!(arn);
    if let Some(chain) = chain {
        body["CertificateChain"] = blob(chain);
    }
    body
}

/// RULE: the validity-period bound is a property of the MATERIAL a call carries, so it holds
/// on a reimport exactly as on a first import — and a reimport it refuses leaves the record
/// stored under the ARN it named exactly as it was, while material inside its window replaces
/// it.
#[tokio::test]
async fn the_window_bound_holds_on_a_reimport() {
    let router = router();

    // The certificate a reimport addresses: minted inside its window, so the first import is
    // admitted and there is a record to protect.
    let first = mint("reimported.period.import.example.com", Key::EcP256, OPEN, false);
    let arn = import(&router, "material inside its window", &import_body(&first)).await;
    let before = stored_facts(&router, &arn).await;

    // An authority for the chain rows: one outside its window, and one inside it, each
    // issuing a leaf of its own so the body really is that leaf's path.
    let closed_authority = mint(
        "closed.period.import.example.com",
        Key::EcP384,
        CLOSED,
        true,
    );
    let open_authority = mint("open.period.import.example.com", Key::EcP384, OPEN, true);
    let leaf_of_closed = mint_issued_by(
        &closed_authority,
        "reimported.period.import.example.com",
        Key::EcP256,
        OPEN,
        false,
    );
    let leaf_of_open = mint_issued_by(
        &open_authority,
        "reimported.period.import.example.com",
        Key::EcP256,
        OPEN,
        false,
    );

    // Rows differ along WHICH body carries the material outside its window (the certificate
    // itself, or the chain offered with it) and which side of the window the instant falls
    // on.
    let expired_leaf = mint("stale.period.import.example.com", Key::EcP256, CLOSED, false);
    let future_leaf = mint(
        "early.period.import.example.com",
        Key::EcP384,
        NOT_YET_OPEN,
        false,
    );
    let rows: Vec<(&str, &Minted, Option<&str>, &str)> = vec![
        (
            "a reimport of material whose window closed",
            &expired_leaf,
            None,
            CERTIFICATE_EXPIRED,
        ),
        (
            "a reimport of material whose window has not opened",
            &future_leaf,
            None,
            CERTIFICATE_NOT_YET_VALID,
        ),
        (
            "a reimport whose chain carries an authority outside its window",
            &leaf_of_closed,
            Some(closed_authority.certificate.as_str()),
            CHAIN_CERTIFICATE_EXPIRED,
        ),
    ];

    for (case, material, chain, message) in &rows {
        let body = reimport_body(material, &arn, *chain);
        refused(&router, case, &body, message).await;

        // The record the refused call addressed is untouched, and no second record was
        // minted for it either.
        let after = stored_facts(&router, &arn).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused reimport leaves the stored certificate as it was, \
             expected {before:?}, got {after:?}"
        );
        let stored = stored_arns(&router).await;
        assert_eq!(
            stored,
            vec![arn.clone()],
            "case {case:?}: a refused reimport stores nothing, got {stored:?}"
        );
    }

    // And material inside its window still replaces the certificate stored under that ARN:
    // the bound refuses the material it is about, not the operation.
    let body = reimport_body(&leaf_of_open, &arn, Some(&open_authority.certificate));
    let replaced = import(&router, "a reimport inside its window", &body).await;
    assert_eq!(
        replaced, arn,
        "case {:?}: a reimport replaces the certificate stored under the ARN it names, got \
         {replaced:?}",
        "a reimport inside its window"
    );
    let (not_before, not_after, serial) = stored_facts(&router, &arn).await;
    assert_eq!(
        (not_before, not_after),
        (
            Some(leaf_of_open.not_before),
            Some(leaf_of_open.not_after)
        ),
        "case {:?}: expected the replacement's own window {:?}, got {:?}",
        "a reimport inside its window",
        (leaf_of_open.not_before, leaf_of_open.not_after),
        (not_before, not_after)
    );
    assert_ne!(
        serial, before.2,
        "case {:?}: the replacement carries its own serial, got {serial:?}",
        "a reimport inside its window"
    );
    let (status, served) = call(
        &router,
        "GetCertificate",
        &json!({ "CertificateArn": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: GetCertificate must answer 200, got {status} {served}",
        "a reimport inside its window"
    );
    assert_eq!(
        served["Certificate"].as_str(),
        Some(leaf_of_open.certificate.as_str()),
        "case {:?}: expected the replacement body back byte for byte, got {served}",
        "a reimport inside its window"
    );
    let stored = stored_arns(&router).await;
    assert_eq!(
        stored,
        vec![arn.clone()],
        "case {:?}: a reimport mints no second ARN, got {stored:?}",
        "a reimport inside its window"
    );
}

/// RULE: every certificate the chain frames is held to its own window, so one outside it is
/// refused whatever position it holds in the body — and a path open throughout is admitted
/// and served back as it was sent.
#[tokio::test]
async fn a_chain_member_outside_its_window_is_refused_at_any_position() {
    let router = router();

    // One hierarchy, three links deep: root -> upper -> lower -> leaf. Beside each
    // authority, a certificate carrying the SAME subject name whose window lies outside the
    // serving instant, so substituting one of those puts the defect at a chosen POSITION of
    // a body that is otherwise the leaf's real path.
    const ROOT: &str = "root.position.import.example.com";
    const UPPER: &str = "upper.position.import.example.com";
    const LOWER: &str = "lower.position.import.example.com";

    let root = mint(ROOT, Key::EcP384, OPEN, true);
    let closed_root = mint(ROOT, Key::EcP384, CLOSED, true);
    let future_root = mint(ROOT, Key::EcP256, NOT_YET_OPEN, true);
    let upper = mint_issued_by(&root, UPPER, Key::EcP256, OPEN, true);
    let closed_upper = mint_issued_by(&root, UPPER, Key::EcP256, CLOSED, true);
    let lower = mint_issued_by(&upper, LOWER, Key::EcP384, OPEN, true);
    let closed_lower = mint_issued_by(&upper, LOWER, Key::EcP384, CLOSED, true);
    let leaf = mint_issued_by(
        &lower,
        "leaf.position.import.example.com",
        Key::EcP256,
        OPEN,
        false,
    );

    // The body a row sends is the path from the leaf's immediate issuer up to the root, with
    // one member swapped for the one outside its window — at position 0, 1 or 2 — plus the
    // intact path, which is the one row the bound admits.
    let rows: Vec<(&str, Vec<&Minted>, Option<&str>)> = vec![
        (
            "the immediate issuer, at position 0, outside its window",
            vec![&closed_lower, &upper, &root],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "an intermediate, at position 1, outside its window",
            vec![&lower, &closed_upper, &root],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "the root, at position 2, outside its window",
            vec![&lower, &upper, &closed_root],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "the root, at position 2, whose window has not opened",
            vec![&lower, &upper, &future_root],
            Some(CHAIN_CERTIFICATE_NOT_YET_VALID),
        ),
        (
            "a shorter path whose single member is outside its window",
            vec![&closed_lower],
            Some(CHAIN_CERTIFICATE_EXPIRED),
        ),
        (
            "the whole path, every member inside its own window",
            vec![&lower, &upper, &root],
            None,
        ),
    ];

    let mut admitted: Vec<String> = Vec::new();
    for (case, path, refusal) in &rows {
        let chain: String = path
            .iter()
            .map(|authority| authority.certificate.as_str())
            .collect();
        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(&chain);

        if let Some(message) = refusal {
            refused(&router, case, &body, message).await;
            continue;
        }

        let arn = import(&router, case, &body).await;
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
        admitted.push(arn);
    }

    admitted.sort();
    let stored = stored_arns(&router).await;
    assert_eq!(
        stored, admitted,
        "case {:?}: only the row whose path is open throughout may be stored, got {stored:?}",
        "every chain position row above"
    );
}
