// SPDX-License-Identifier: CC0-1.0

//! That the ANSWER an import gets is a property of the MATERIAL it carries and of nothing else,
//! driven end to end over the wire.
//!
//! RULE under test: `ImportCertificate` judges the bodies the request carries — their encoding,
//! the key pair they state, the names and the facts the certificate's own DER asserts — so the
//! same bodies get the same answer whenever they are submitted. How much real time has passed
//! since a certificate was produced is no property of the request, so the validity window its
//! DER carries is a fact the record REPORTS (`NotBefore`, `NotAfter`, read out of that DER)
//! rather than a bound the import is held to, and the same holds for every member of the chain
//! offered with it.
//!
//! What this suite pins, beside the window tables of
//! [`crate::imported_certificate_validity_window`] and
//! [`crate::import_material_window_against_the_clock`], is the INVARIANT itself: one body is
//! submitted TWICE, and the two answers — the status, and the window the record reports — are
//! required to agree, over material whose window closed long ago, closed recently, is open and
//! has not opened yet. A reading that consulted the clock would have to answer one of those
//! pairs differently from the other, since only the clock moves between the two calls.
//!
//! The rows span what the rule generalises over: where the window sits relative to the instant
//! the suite runs at (closed decades ago, closed recently, open, not yet open), how long the
//! window is, whether the material is offered with a CHAIN whose own window has closed, and
//! whether the second call is a fresh import or a REIMPORT onto the ARN the first one minted
//! ("include this argument only when you want to replace a previously imported certificate").
//!
//! Every certificate here is built by `rcgen` — something other than the code under test — and
//! every call goes through the same router the emulator serves production traffic on, with each
//! import read back through `DescribeCertificate` and `GetCertificate`.

use serde_json::json;

use crate::certificate_import::{blob, generate, import, import_body, Authority, Blueprint};
use crate::certificate_lifecycle::{call, describe, router};

/// One row: what it exercises and the `(not_before, not_after)` years to generate the
/// certificate with. The years are absolute, so each row keeps the same relation to the clock
/// whenever the suite runs.
type Row<'a> = (&'a str, (i32, i32));

/// The rows, over where the window sits relative to any instant this suite can run at.
fn rows() -> Vec<Row<'static>> {
    vec![
        ("a window that closed decades ago", (1998, 1999)),
        ("a window that closed recently", (2015, 2016)),
        ("a window open across any instant this runs at", (2020, 2100)),
        ("a window that has not opened yet", (2990, 2999)),
    ]
}

/// The window `DescribeCertificate` reports for `arn`, as the pair of epoch seconds a client
/// reads it through.
async fn reported_window(
    router: &smithy_server_runtime::MultiServiceRouter,
    arn: &str,
) -> (Option<f64>, Option<f64>) {
    let detail = describe(router, arn).await;
    (
        detail["NotBefore"].as_f64(),
        detail["NotAfter"].as_f64(),
    )
}

/// RULE: one body, submitted twice, is answered the same way both times — admitted, and reporting
/// the window its own DER carries — wherever that window sits relative to the clock.
#[tokio::test]
async fn one_body_gets_one_answer_whatever_the_clock_says() {
    let router = router();

    for (index, (case, validity)) in rows().into_iter().enumerate() {
        let common_name = format!("row-{index}.material.import.example.com");
        let generated = generate(&Blueprint {
            common_name: Some(common_name.as_str()),
            validity,
            ..Blueprint::default()
        });
        let body = import_body(&generated);

        // The first call: the material is admitted and the record reports the window the
        // certificate's own DER carries.
        let first = import(&router, case, &body).await;
        let window = reported_window(&router, &first).await;
        assert_eq!(
            window,
            (Some(generated.not_before), Some(generated.not_after)),
            "case {case:?}: expected the window {:?} the certificate's own DER carries, got \
             {window:?}",
            (generated.not_before, generated.not_after)
        );

        // The same body again, as a fresh import: the same answer, so nothing about the first
        // call or the clock between them changed what the material earns.
        let second = import(&router, &format!("{case}, submitted again"), &body).await;
        assert_eq!(
            reported_window(&router, &second).await,
            window,
            "case {case:?}: the same body must report the same window on a second import"
        );

        // And as a REIMPORT onto the ARN the first call minted, which replaces the certificate
        // stored under it rather than minting a second one.
        let mut reimport = body.clone();
        reimport["CertificateArn"] = json!(first);
        let replaced = import(&router, &format!("{case}, reimported onto its own ARN"), &reimport)
            .await;
        assert_eq!(
            replaced, first,
            "case {case:?}: a reimport replaces the certificate stored under the ARN it names"
        );
        assert_eq!(
            reported_window(&router, &first).await,
            window,
            "case {case:?}: the replaced record must still report the material's own window"
        );

        // The material itself is served back byte for byte, whatever its window.
        let (status, served) = call(
            &router,
            "GetCertificate",
            &json!({ "CertificateArn": first }),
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
    }
}

/// RULE: the chain offered with a certificate is held to being that certificate's path and to its
/// encoding — never to its members' windows — so an authority whose own window closed decades ago
/// still carries the leaf it issued into the store, and the chain is served back as it was sent.
#[tokio::test]
async fn a_closed_authority_still_carries_its_leaf_into_the_store() {
    let router = router();

    let closed_root = Authority::root("closed.material.import.example.com", (1998, 1999));
    let intermediate = closed_root.subordinate("mid.material.import.example.com", (2000, 2001));

    for (case, issuer, path) in [
        (
            "a root whose window closed decades ago",
            &closed_root,
            vec![&closed_root],
        ),
        (
            "an intermediate whose window closed, above a closed root",
            &intermediate,
            vec![&intermediate, &closed_root],
        ),
    ] {
        let leaf = issuer.issues(&Blueprint {
            common_name: Some("leaf.material.import.example.com"),
            // A leaf whose own window has closed as well, so no member of the path is one the
            // clock could admit.
            validity: (2015, 2016),
            ..Blueprint::default()
        });
        let chain: String = path.iter().map(|authority| authority.pem.as_str()).collect();
        let mut body = import_body(&leaf);
        body["CertificateChain"] = blob(&chain);

        let arn = import(&router, case, &body).await;
        let detail = describe(&router, &arn).await;
        assert_eq!(
            detail["Issuer"].as_str(),
            Some(issuer.common_name.as_str()),
            "case {case:?}: expected the Issuer read from the leaf's own DER, got {detail}"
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
    }
}
