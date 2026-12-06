// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what the `CertificateChain` body of an `ImportCertificate` call IS
//! to ACM — material the certificate is served with rather than a path the import is
//! verified against — and for the sentence each refusal of imported MATERIAL carries.
//!
//! RULE under test: the guidelines `ImportCertificate` documents hold the material to its
//! encoding, its key and its validity window — "the certificate, private key, and
//! certificate chain must be PEM-encoded" and "the current time must be between the Not
//! Before and Not After certificate fields" — and say nothing about the chain issuing the
//! certificate, so whichever authorities a `CertificateChain` names, in whatever count and
//! order, the import is ADMITTED, the body is stored and handed back verbatim, and every
//! fact the record reports — `Issuer` above all — stays the one the imported certificate's
//! OWN DER carries. What the rule does refuse — a chain that is not a PEM encoding of
//! certificates, a well-formed PEM of another type, and material the serving instant falls
//! outside the validity window of, the certificate's own or a chain member's — is refused
//! with `ValidationException` (HTTP 400) under that defect's own fixed sentence, carrying
//! nothing of the request, and leaves every record already stored exactly as it was.
//!
//! What this suite adds to the chain and window tables of
//! [`crate::import_material_window_against_the_clock`] and
//! [`crate::import_certificate_validity_period`]:
//!
//! 1. the chain FORM is varied — one, two and three members, strangers only, a stranger
//!    hierarchy's own path, a mixture of the real issuer with strangers, the real path with
//!    its root left out, the real path in reverse, and a certificate that is no authority at
//!    all — while the leaf of every row is issued by the SAME authority, so a reading that
//!    took `Issuer` or the stored chain from the body could not report the same answer
//!    across the table;
//! 2. the chain comes back with the same PEM blocks in the same order, not merely as equal
//!    text;
//! 3. a record stored by an earlier import is byte-identical after every class of material
//!    refusal — serial, issuer, window, body and chain — so a refusal is an answer about the
//!    material it was given and touches nothing else.
//!
//! Every certificate here is minted by `rcgen` and `aws-lc-rs` — something other than the
//! code under test — with its window placed in whole hours and days from the instant the
//! suite runs at, and every call goes through the same router the emulator serves production
//! traffic on.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_import::{blob, import};
use crate::certificate_lifecycle::{call, describe, router};
use crate::import_material_window_against_the_clock::{
    import_body, mint, mint_issued_by, refused, stored_arns, Key, Minted, CERTIFICATE_EXPIRED,
    CERTIFICATE_NOT_YET_VALID, CHAIN_CERTIFICATE_EXPIRED, CHAIN_CERTIFICATE_NOT_YET_VALID,
    CHAIN_NOT_PEM, CHAIN_WRONG_PEM, DAY, HOUR,
};

/// A window the serving instant falls well inside, whenever the suite runs.
const OPEN: (i64, i64) = (-200 * DAY, 200 * DAY);

/// A window that closed before the suite could start — by an hour at the very least, so no
/// row's verdict turns on how fast the host runs.
const CLOSED: (i64, i64) = (-200 * DAY, -HOUR);

/// A window that has not opened yet, by an hour at the very least.
const NOT_YET_OPEN: (i64, i64) = (HOUR, 200 * DAY);

/// The pre-encapsulation boundary a PEM certificate message opens with (RFC 7468 section 2).
const PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

/// The post-encapsulation boundary it closes with.
const PEM_END: &str = "-----END CERTIFICATE-----";

/// The PEM certificate blocks `text` frames, in the order it frames them — each from its
/// BEGIN boundary through its END boundary. A chain is a SEQUENCE, so this is what tells
/// "the same certificates in the same order" from "the same number of bytes".
fn pem_blocks(text: &str) -> Vec<&str> {
    text.match_indices(PEM_BEGIN)
        .filter_map(|(at, _)| {
            let block = text.get(at..)?;
            let end = block.find(PEM_END)? + PEM_END.len();
            block.get(..end)
        })
        .collect()
}

/// `GetCertificate`'s answer for `arn`, requiring success: the material ACM hands back for
/// the record, which is where a stored chain is read.
async fn get_certificate(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, response) =
        call(router, "GetCertificate", &json!({ "CertificateArn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCertificate must answer 200, got {status} {response}"
    );
    response
}

/// Everything a record REPORTS about the certificate stored under `arn`: the facts
/// `DescribeCertificate` projects out of its DER beside the two bodies `GetCertificate`
/// serves. What a call about other material may not change.
async fn stored_record(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> (Value, Option<String>, Option<String>) {
    let detail = describe(router, arn).await;
    let served = get_certificate(router, case, arn).await;
    (
        json!({
            "Status": detail["Status"].clone(),
            "Serial": detail["Serial"].clone(),
            "Issuer": detail["Issuer"].clone(),
            "Subject": detail["Subject"].clone(),
            "NotBefore": detail["NotBefore"].clone(),
            "NotAfter": detail["NotAfter"].clone(),
        }),
        served["Certificate"].as_str().map(str::to_string),
        served["CertificateChain"].as_str().map(str::to_string),
    )
}

/// RULE: whether the certificates a `CertificateChain` frames are the imported
/// certificate's own path is no part of what the import reads, so a chain of any form is
/// admitted, stored and served back with the same blocks in the same order, and the
/// authority the record names is the one the LEAF's own DER carries.
#[tokio::test]
async fn a_chain_of_any_form_is_admitted_and_served_back_as_sent() {
    let router = router();

    // The one hierarchy every leaf below really descends from: every row's leaf is issued by
    // the SAME authority, so the `Issuer` each record reports must be the same name however
    // the chain offered with it is built.
    const REAL_ROOT: &str = "real-root.form.import.example.com";
    const REAL_ISSUER: &str = "real-issuer.form.import.example.com";
    let real_root = mint(REAL_ROOT, Key::EcP384, OPEN, true);
    let real_issuer = mint_issued_by(&real_root, REAL_ISSUER, Key::EcP256, OPEN, true);

    // Authorities that issued these leaves nothing: two self-signed strangers, and a whole
    // stranger hierarchy whose own two-link path a row offers as the chain.
    let stranger_a = mint("stranger-a.form.import.example.com", Key::EcP256, OPEN, true);
    let stranger_b = mint("stranger-b.form.import.example.com", Key::EcP384, OPEN, true);
    let stranger_root = mint(
        "stranger-root.form.import.example.com",
        Key::EcP384,
        OPEN,
        true,
    );
    let stranger_intermediate = mint_issued_by(
        &stranger_root,
        "stranger-intermediate.form.import.example.com",
        Key::EcP256,
        OPEN,
        true,
    );
    // A certificate that asserts it is no authority at all: still a certificate, so still
    // material a chain may carry.
    let not_an_authority = mint("no-ca.form.import.example.com", Key::EcP256, OPEN, false);

    // Rows differ along the FORM of the chain: how many members it carries, whether any of
    // them issued the leaf, in which order, and whether a member is an authority at all.
    let rows: Vec<(&str, Vec<&Minted>)> = vec![
        (
            "one self-signed stranger that issued the leaf nothing",
            vec![&stranger_a],
        ),
        (
            "two strangers, neither on the leaf's path",
            vec![&stranger_a, &stranger_b],
        ),
        (
            "a stranger hierarchy's own path, its root last",
            vec![&stranger_intermediate, &stranger_root],
        ),
        (
            "three members mixing the real issuer between strangers",
            vec![&stranger_a, &real_issuer, &stranger_b],
        ),
        (
            "the leaf's own immediate issuer alone, its root left out",
            vec![&real_issuer],
        ),
        (
            "the leaf's own path in reverse, its root first",
            vec![&real_root, &real_issuer],
        ),
        (
            "a certificate that is no authority at all",
            vec![&not_an_authority],
        ),
    ];

    let mut admitted: Vec<String> = Vec::new();
    for (index, (case, path)) in rows.iter().enumerate() {
        let common_name = format!("leaf-{index}.form.import.example.com");
        let leaf = mint_issued_by(&real_issuer, &common_name, Key::EcP256, OPEN, false);
        let chain: String = path
            .iter()
            .map(|member| member.certificate.as_str())
            .collect();

        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(&chain);
        let arn = import(&router, case, &body).await;

        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["Status"].as_str(),
            Some("ISSUED"),
            "case {case:?}: an admitted import is issued, got {detail}"
        );
        assert_eq!(
            detail["Type"].as_str(),
            Some("IMPORTED"),
            "case {case:?}: an admitted import is typed IMPORTED, got {detail}"
        );
        assert_eq!(
            detail["DomainName"].as_str(),
            Some(common_name.as_str()),
            "case {case:?}: expected the leaf's own subject name, got {detail}"
        );
        assert_eq!(
            detail["Issuer"].as_str(),
            Some(REAL_ISSUER),
            "case {case:?}: expected the Issuer read from the leaf's own DER ({REAL_ISSUER:?}), \
             got {detail}"
        );
        assert_eq!(
            detail["NotAfter"].as_f64(),
            Some(leaf.not_after),
            "case {case:?}: expected the leaf's own NotAfter {}, got {detail}",
            leaf.not_after
        );

        let served = get_certificate(&router, case, &arn).await;
        assert_eq!(
            served["Certificate"].as_str(),
            Some(leaf.certificate.as_str()),
            "case {case:?}: expected the leaf back byte for byte, got {served}"
        );
        let handed_back = served["CertificateChain"].as_str().unwrap_or_default();
        assert_eq!(
            handed_back, chain,
            "case {case:?}: expected the chain back byte for byte, got {handed_back:?}"
        );
        let blocks = pem_blocks(handed_back);
        assert_eq!(
            blocks,
            pem_blocks(&chain),
            "case {case:?}: expected the same PEM blocks in the same order, got {blocks:?}"
        );
        assert_eq!(
            blocks.len(),
            path.len(),
            "case {case:?}: expected {} PEM blocks back, got {}",
            path.len(),
            blocks.len()
        );

        admitted.push(arn);
    }

    // Every row was admitted, each under its own record: a chain decides nothing about
    // whether the certificate is stored.
    admitted.sort();
    let listed = stored_arns(&router).await;
    assert_eq!(
        listed, admitted,
        "case {:?}: every chain form above must be stored, got {listed:?}",
        "every chain form row"
    );
}

/// RULE: a refusal is an answer about the material the call carried, so each class of
/// defective material is refused under its own sentence and the record an earlier import
/// stored is left byte-identical — nothing of it moved, replaced or dropped.
#[tokio::test]
async fn a_material_refusal_leaves_a_stored_record_byte_identical() {
    let router = router();

    // The record to protect: a leaf imported with its own two-link path, admitted and read
    // back so there is a full set of reported facts to compare against.
    let root = mint("root.untouched.import.example.com", Key::EcP384, OPEN, true);
    let issuer = mint_issued_by(
        &root,
        "issuer.untouched.import.example.com",
        Key::EcP256,
        OPEN,
        true,
    );
    let control = mint_issued_by(
        &issuer,
        "control.untouched.import.example.com",
        Key::EcP256,
        OPEN,
        false,
    );
    let control_chain = format!("{}{}", issuer.certificate, root.certificate);
    let mut control_body = import_body(&control);
    control_body["CertificateChain"] = blob(&control_chain);
    let control_arn = import(&router, "the control import", &control_body).await;
    let before = stored_record(&router, "the control import", &control_arn).await;

    // The material each refusal row carries: a leaf whose own window lies outside the
    // serving instant on either side, and an open leaf offered with a chain the rule
    // refuses — one per defect class, each row's leaf carrying a domain of its own so
    // anything stored for it would show.
    let expired_leaf = mint(
        "expired.untouched.import.example.com",
        Key::EcP256,
        CLOSED,
        false,
    );
    let future_leaf = mint(
        "future.untouched.import.example.com",
        Key::EcP384,
        NOT_YET_OPEN,
        false,
    );
    let closed_authority = mint(
        "closed-ca.untouched.import.example.com",
        Key::EcP256,
        CLOSED,
        true,
    );
    let future_authority = mint(
        "future-ca.untouched.import.example.com",
        Key::EcP384,
        NOT_YET_OPEN,
        true,
    );
    let open_leaf = mint("open.untouched.import.example.com", Key::EcP256, OPEN, false);

    let with_chain = |leaf: &Minted, chain: &str| {
        let mut body = import_body(leaf);
        body["CertificateChain"] = blob(chain);
        body
    };
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "material whose own window has closed",
            import_body(&expired_leaf),
            CERTIFICATE_EXPIRED,
        ),
        (
            "material whose own window has not opened",
            import_body(&future_leaf),
            CERTIFICATE_NOT_YET_VALID,
        ),
        (
            "a chain member whose window has closed",
            with_chain(&open_leaf, &closed_authority.certificate),
            CHAIN_CERTIFICATE_EXPIRED,
        ),
        (
            "a chain member whose window has not opened",
            with_chain(&open_leaf, &future_authority.certificate),
            CHAIN_CERTIFICATE_NOT_YET_VALID,
        ),
        (
            "a chain whose CERTIFICATE block holds no base64",
            with_chain(
                &open_leaf,
                "-----BEGIN CERTIFICATE-----\nnot-base64!!!\n-----END CERTIFICATE-----\n",
            ),
            CHAIN_NOT_PEM,
        ),
        (
            "a chain framing no PEM message at all",
            with_chain(&open_leaf, "not a certificate chain\n"),
            CHAIN_NOT_PEM,
        ),
        (
            "a private key handed in as the chain",
            with_chain(&open_leaf, &open_leaf.private_key),
            CHAIN_WRONG_PEM,
        ),
    ];

    for (case, body, message) in &rows {
        refused(&router, case, body, message).await;

        // The store holds exactly the control record, and every fact it reports is the one it
        // reported before the refusal — body and chain included.
        let listed = stored_arns(&router).await;
        assert_eq!(
            listed,
            vec![control_arn.clone()],
            "case {case:?}: a refusal stores nothing, got {listed:?}"
        );
        let after = stored_record(&router, case, &control_arn).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refusal leaves the stored record as it was, expected {before:?}, \
             got {after:?}"
        );
    }

    // And the control's chain is still the sequence it was imported with, read as blocks:
    // no refusal replaced it with a path of the service's own.
    let (_, _, chain) =
        stored_record(&router, "the control after every refusal", &control_arn).await;
    let served = chain.unwrap_or_default();
    let blocks = pem_blocks(&served);
    assert_eq!(
        blocks,
        pem_blocks(&control_chain),
        "case {:?}: expected the control's own two chain blocks in order, got {blocks:?}",
        "the control after every refusal"
    );
}
