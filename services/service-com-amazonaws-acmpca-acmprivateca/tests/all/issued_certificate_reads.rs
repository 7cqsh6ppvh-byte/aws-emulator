// SPDX-License-Identifier: CC0-1.0

//! Which refusal `GetCertificate` answers for a certificate it cannot serve.
//!
//! The rule under test: a read resolves the CERTIFICATE the request names on the private CA
//! it names BEFORE the authority's lifecycle status is judged, in every status that CA still
//! serves the certificates it holds in. A certificate the CA HOLDS is served there — serving
//! one needs no signing key, which is how a root CA's own self-signed certificate is read
//! back while the CA still waits to be given one — and an ARN the CA holds no record of is
//! the absence of that CERTIFICATE (HTTP 400 `ResourceNotFoundException` with the service's
//! one fixed sentence, which names no ARN), which is terminal. What displaces that answer is
//! a status in which the authority reaches NONE of the certificates it could hold: a CA whose
//! creation has not completed, and a CA a deletion withdrew from service. Both are answered
//! about the AUTHORITY (HTTP 400 `InvalidStateException` with the service's one sentence
//! about the authority, built out of the `CertificateAuthorityArn` the request carried),
//! which a caller clears by waiting the creation out or by restoring the CA.
//! `RevokeCertificate` reads the serial a request names with that same precedence, so the two
//! operations cannot disagree about what is absent and what is a state — which the last test
//! here asserts side by side, over each status the CA's key could not have signed in.
//!
//! `RequestInProgressException` keeps the one thing it says: the certificate asked for is
//! still being minted, so the same request later succeeds.
//!
//! The certificate a private CA holds of its OWN is read the same way, by
//! `GetCertificateAuthorityCertificate`: the authority's status decides first, so the CA
//! certificate and the chain it was activated with are served in every status the CA still
//! serves what it holds in, and a status that reaches none of them is answered about the
//! AUTHORITY — with the sentence that read's refusal carries. A deletion is what a caller
//! reaches that answer through, and a restore is what clears it, the stored certificate
//! untouched throughout. The report a CA makes about the certificates it issued
//! (`CreateCertificateAuthorityAuditReport`) is out of reach in those same statuses.
//!
//! The rows differ along what the rule generalises over: the status the CA rests in (every
//! member `CertificateAuthorityStatus` declares), the stages a CA passes through before and
//! after its key has signed anything, and the way a certificate ARN fails to resolve on it
//! (a serial it never allocated, a shorter one, another spelling of one, a serial another
//! authority allocated, and another authority's certificate ARN).
//!
//! Most cases here put the CA in the status they are about, so the transition the clock owes
//! cannot settle a row out from under them. The last two cases do the opposite and reach every
//! status THROUGH THE API — created and polled for, deleted, restored — so what the clock
//! settles a brand-new private CA into is itself part of what they assert: a caller that waits
//! a creation out and then asks about a certificate nobody ever issued is told that certificate
//! is absent, which is terminal, rather than being told to keep waiting.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_acmpca_acmprivateca::ops::types::CERTIFICATE_AUTHORITY_STATUS_VALUES;
use service_com_amazonaws_acmpca_acmprivateca::state::{
    not_in_state_to_have_ca_certificate_message, not_in_state_to_have_issued_message,
    CERTIFICATE_NOT_FOUND_MESSAGE, ISSUANCE_INVALID_STATE_MESSAGE, STATUS_ACTIVE, STATUS_CREATING,
    STATUS_DELETED, STATUS_DISABLED, STATUS_EXPIRED, STATUS_FAILED, STATUS_PENDING_CERTIFICATE,
};

use crate::ca_certificate_chain_import::Authority;
use crate::delete_certificate_authority::force_status;
use crate::private_ca_lifecycle::{
    active_ca, blob, certificate_der, csr_pem, own_ca_certificate, root_ca_request, serial_in,
    string, subordinate_ca_request, wait_for_the_clock, Emulator,
};
use crate::resource_policy::error_message;

/// The template that produces a ROOT CA's own certificate.
const ROOT_CA_TEMPLATE: &str = "arn:aws:acm-pca:::template/RootCACertificate/V1";

/// The whole sentence Amazon Web Services Private CA refuses an absent certificate with:
/// fixed text, with no part of it taken from the request or from the store.
const ABSENT_CERTIFICATE_SENTENCE: &str = "Could not find specified certificate.";

/// The whole sentence Amazon Web Services Private CA refuses a certificate read on an
/// authority that serves none of its certificates with: fixed text around the
/// `CertificateAuthorityArn` the request carried, which is the only value in it.
fn not_ready_sentence(ca_arn: &str) -> String {
    format!(
        "The certificate authority {ca_arn} is not in the correct state to have issued \
         certificates."
    )
}

/// Every `CertificateAuthorityStatus` the model declares, against whether a CA resting in it
/// still SERVES the certificates it holds — which is also what decides the refusal an ARN it
/// holds no record of earns.
///
/// Two statuses reach none of the certificates a CA could hold. A CA whose creation has not
/// completed has published no certification request and taken no certificate, so nothing has
/// been signed under it. A deletion withdraws a private CA from service until it is restored
/// — "the CA won't be permanently deleted until the restoration period has passed"
/// (`DeleteCertificateAuthority` docs) — so nothing it holds is reached through it either. In
/// both, every read is answered for the AUTHORITY's state. A CA in any other status serves
/// what it holds and answers about the certificate the request named, whether or not that
/// status is one the CA's key could already have signed in: reading a stored certificate back
/// uses no key at all.
const READS_BY_STATUS: &[(&str, bool)] = &[
    (STATUS_CREATING, false),
    (STATUS_PENDING_CERTIFICATE, true),
    (STATUS_ACTIVE, true),
    (STATUS_DISABLED, true),
    (STATUS_EXPIRED, true),
    (STATUS_FAILED, true),
    (STATUS_DELETED, false),
];

/// The ways a certificate ARN under `ca_arn` names no certificate that CA holds: serials of
/// different lengths and spellings that the CA never allocated.
fn unresolvable_certificate_arns(ca_arn: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "a 32-character serial the CA never allocated",
            format!("{ca_arn}/certificate/0123456789abcdef0123456789abcdef"),
        ),
        (
            "a shorter serial",
            format!("{ca_arn}/certificate/0123456789abcdef"),
        ),
        (
            "a serial spelled in upper-case hex",
            format!("{ca_arn}/certificate/0123456789ABCDEF0123456789ABCDEF"),
        ),
    ]
}

/// A `GetCertificate` body.
fn read(ca_arn: &str, certificate_arn: &str) -> serde_json::Value {
    json!({"CertificateAuthorityArn": ca_arn, "CertificateArn": certificate_arn})
}

/// Create a CA and leave it where creation leaves it, answering its ARN.
async fn created_ca(emulator: &Emulator, common_name: &str) -> String {
    let created = emulator
        .ok(common_name, "CreateCertificateAuthority", &root_ca_request(common_name))
        .await;
    string(&created, "CertificateAuthorityArn", common_name)
}

/// Have `ca_arn` issue an end-entity certificate, answering its ARN once the issuance the
/// clock owed has come due.
async fn issued_certificate(emulator: &Emulator, case: &str, ca_arn: &str, label: &str) -> String {
    let issued = emulator
        .ok(
            case,
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": ca_arn,
                "Csr": blob(&csr_pem(label)),
                "SigningAlgorithm": "SHA256WITHRSA",
                "Validity": {"Type": "DAYS", "Value": 30},
                "IdempotencyToken": label,
            }),
        )
        .await;
    let arn = string(&issued, "CertificateArn", case);
    // A test may wait for a due instant; a handler may not.
    wait_for_the_clock();
    arn
}

/// Require `GetCertificate` to report the absence of the CERTIFICATE, with the service's
/// fixed sentence and nothing of the request inside it.
async fn reports_the_certificate_as_absent(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    certificate_arn: &str,
) {
    let refused = emulator
        .refused(
            case,
            "GetCertificate",
            &read(ca_arn, certificate_arn),
            "ResourceNotFoundException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message, ABSENT_CERTIFICATE_SENTENCE,
        "case {case:?}: expected the sentence about the certificate, got {message:?}"
    );
    assert!(
        !message.contains(ca_arn) && !message.contains(certificate_arn),
        "case {case:?}: the sentence is fixed text and names no ARN, got {message:?}"
    );
}

/// Require `GetCertificate` to report the AUTHORITY's state, with the service's sentence for
/// it built out of the CA ARN the request carried.
async fn reports_the_authority_as_not_in_state(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    certificate_arn: &str,
) {
    let refused = emulator
        .refused(
            case,
            "GetCertificate",
            &read(ca_arn, certificate_arn),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message,
        not_ready_sentence(ca_arn),
        "case {case:?}: expected the sentence about the authority, got {message:?}"
    );
    assert!(
        message.contains(ca_arn) && !message.contains("/certificate/"),
        "case {case:?}: the only value in the sentence is the CA ARN, asked for \
         {certificate_arn:?}, got {message:?}"
    );
}

/// The service's constant and the sentence it has to spell are one string, so a reworded
/// constant cannot pass unnoticed.
#[test]
fn the_absent_certificate_sentence_is_the_services_fixed_text() {
    assert_eq!(
        CERTIFICATE_NOT_FOUND_MESSAGE, ABSENT_CERTIFICATE_SENTENCE,
        "the absent-certificate refusal carries one fixed sentence, got \
         {CERTIFICATE_NOT_FOUND_MESSAGE:?}"
    );
}

/// The state refusal's sentence is fixed text with ONE value interpolated — the CA ARN —
/// so it reads differently for two authorities and the same for one.
#[test]
fn the_not_ready_sentence_interpolates_only_the_authority_arn() {
    let arns = [
        "arn:aws:acm-pca:eu-west-1:000000000000:certificate-authority/\
         11111111-2222-4333-8444-555555555555",
        "arn:aws:acm-pca:us-east-1:123456789012:certificate-authority/short-id",
    ];
    for arn in arns {
        let message = not_in_state_to_have_issued_message(arn);
        assert_eq!(
            message,
            not_ready_sentence(arn),
            "case {arn:?}: expected the service's state sentence, got {message:?}"
        );
    }
    assert_ne!(
        not_in_state_to_have_issued_message(arns[0]),
        not_in_state_to_have_issued_message(arns[1]),
        "the sentence carries the CA ARN of the request it answers"
    );
}

/// [`READS_BY_STATUS`] spans the whole enum, so a member the model gains cannot go untested.
#[test]
fn the_status_table_spans_the_status_enum() {
    let mut covered: Vec<&str> = READS_BY_STATUS.iter().map(|(status, _)| *status).collect();
    covered.sort_unstable();
    let mut declared: Vec<&str> = CERTIFICATE_AUTHORITY_STATUS_VALUES.to_vec();
    declared.sort_unstable();
    assert_eq!(
        covered, declared,
        "the table must span every CertificateAuthorityStatus the model declares, got \
         {covered:?} against {declared:?}"
    );
}

/// Every status a private CA can rest in, crossed with every way a certificate ARN fails to
/// resolve on it: the answer names the CERTIFICATE in every status the authority serves reads
/// in, and names the AUTHORITY's state in the statuses that serve none of its certificates at
/// all, where it is answered for the certificate the CA does hold as much as for one it does
/// not.
#[tokio::test]
async fn which_refusal_a_read_answers_follows_the_status_the_authority_rests_in() {
    let emulator = Emulator::new();
    let case = "certificate reads by status";
    let (ca_arn, _certificate) = active_ca(&emulator, "read-statuses").await;
    let (other_arn, _other) = active_ca(&emulator, "another-authority").await;
    let foreign = issued_certificate(&emulator, case, &other_arn, "foreign-leaf").await;
    let held = issued_certificate(&emulator, case, &ca_arn, "held-leaf").await;
    // The certificate body and chain the CA serves for it while it is ACTIVE, which is what
    // every serving status below has to keep answering, byte for byte.
    let issued = emulator
        .ok(case, "GetCertificate", &read(&ca_arn, &held))
        .await;
    let certificate = string(&issued, "Certificate", case);
    assert!(
        certificate.contains("-----BEGIN CERTIFICATE-----"),
        "case {case:?}: expected the PEM the CA issued, got {certificate:?}"
    );

    for (status, serves) in READS_BY_STATUS {
        let row = format!("a certificate read on a {status} CA");
        force_status(&emulator, &ca_arn, status, &row);

        let mut rows = unresolvable_certificate_arns(&ca_arn);
        rows.push((
            "a serial another authority allocated, presented under this CA",
            format!(
                "{ca_arn}/certificate/{}",
                serial_in(&foreign, "the neighbour's certificate")
            ),
        ));
        rows.push(("another authority's certificate ARN", foreign.clone()));

        // The read resolves the certificate first, so an unresolvable ARN is the absence of
        // that certificate in every status the CA serves reads in; a status that reaches
        // none of its certificates answers for the authority instead.
        for (named, certificate_arn) in &rows {
            let case = format!("{row} naming {named}");
            if *serves {
                reports_the_certificate_as_absent(&emulator, &case, &ca_arn, certificate_arn)
                    .await;
            } else {
                reports_the_authority_as_not_in_state(&emulator, &case, &ca_arn, certificate_arn)
                    .await;
            }
        }

        // The certificate the CA did issue is served in every status it still serves its
        // certificates in, and is refused for the AUTHORITY in the statuses that serve
        // none.
        let case = format!("{row}: the certificate the CA holds");
        if *serves {
            let served = emulator
                .ok(&case, "GetCertificate", &read(&ca_arn, &held))
                .await;
            assert_eq!(
                served, issued,
                "case {case:?}: expected the certificate the CA issued, served as it was \
                 stored, got {served:?}"
            );
        } else {
            reports_the_authority_as_not_in_state(&emulator, &case, &ca_arn, &held).await;
        }
    }
}

/// A CA whose key has signed nothing holds no certificate for any ARN a request can name, and
/// which refusal that earns is the stage the authority rests in. While its creation has not
/// completed it reaches none of the certificates it could hold, so the answer is about the
/// AUTHORITY — a state a caller waits out. Once creation has settled, the CA serves what it
/// holds, so the answer is the terminal absence of the certificate the request asked for
/// rather than a state that would have the caller wait for a certificate nobody ever issued.
#[tokio::test]
async fn a_ca_that_has_issued_nothing_answers_for_the_stage_it_rests_in() {
    let emulator = Emulator::new();
    // Two authorities: one read while creation has not settled yet, one read after it has.
    let creating = created_ca(&emulator, "creating-root").await;
    let pending = created_ca(&emulator, "pending-root").await;
    // A certificate that really exists, issued by a third CA, so the foreign-ARN row below
    // is about an ARN the service really resolves elsewhere.
    let (active, _) = active_ca(&emulator, "signed-neighbour").await;
    let case = "a leaf of the active CA";
    let issued = emulator
        .ok(
            case,
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": active,
                "Csr": blob(&csr_pem("an-end-entity")),
                "SigningAlgorithm": "SHA256WITHRSA",
                "Validity": {"Type": "DAYS", "Value": 30},
            }),
        )
        .await;
    let leaf = string(&issued, "CertificateArn", case);

    // (the stage, the CA it is read on, whether that CA still serves the certificates it
    // could hold — which the CREATING -> PENDING_CERTIFICATE transition the clock owes is
    // what settles). Each stage's status is written into the store, so that transition cannot
    // settle a row out from under the test.
    let stages: &[(&str, &str, bool)] = &[
        ("a CA still being created", creating.as_str(), false),
        ("a CA waiting for its certificate", pending.as_str(), true),
    ];
    for (stage, ca_arn, serves) in stages {
        let status = if *serves {
            STATUS_PENDING_CERTIFICATE
        } else {
            STATUS_CREATING
        };
        force_status(&emulator, ca_arn, status, stage);
        let mut rows = unresolvable_certificate_arns(ca_arn);
        rows.push(("a certificate another authority issued", leaf.clone()));
        for (row, certificate_arn) in rows {
            let case = format!("{stage}: {row}");
            if *serves {
                reports_the_certificate_as_absent(&emulator, &case, ca_arn, &certificate_arn)
                    .await;
            } else {
                reports_the_authority_as_not_in_state(&emulator, &case, ca_arn, &certificate_arn)
                    .await;
            }
        }
    }
}

/// A CA that HAS signed something answers for the CERTIFICATE just as one that has not: an
/// ARN it holds no record of is the absent certificate on an active CA, on a disabled one and
/// on the CA that has only signed its own root certificate, while the certificate it did
/// issue is served throughout.
#[tokio::test]
async fn a_ca_that_has_signed_answers_for_the_certificate_at_every_stage() {
    let emulator = Emulator::new();
    let (active, _) = active_ca(&emulator, "served-root").await;

    // A certificate that really exists — issued by the ACTIVE CA — so the foreign-ARN row
    // below is about which authority holds the certificate rather than about a made-up ARN.
    let case = "a leaf of the active CA";
    let issued = emulator
        .ok(
            case,
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": active,
                "Csr": blob(&csr_pem("an-end-entity")),
                "SigningAlgorithm": "SHA256WITHRSA",
                "Validity": {"Type": "DAYS", "Value": 30},
            }),
        )
        .await;
    let leaf = string(&issued, "CertificateArn", case);
    wait_for_the_clock();
    emulator.ok(case, "GetCertificate", &read(&active, &leaf)).await;

    // A CA still waiting for its certificate, which has nonetheless signed one: the root
    // certificate it signs for itself. Its key has been used, so it reads like the others.
    let signing = created_ca(&emulator, "self-signing-root").await;
    wait_for_the_clock();
    let csr = string(
        &emulator
            .ok(
                "a pending CA signing for itself",
                "GetCertificateAuthorityCsr",
                &json!({"CertificateAuthorityArn": signing}),
            )
            .await,
        "Csr",
        "a pending CA signing for itself",
    );
    emulator
        .ok(
            "a pending CA signing for itself",
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": signing,
                "Csr": blob(&csr),
                "SigningAlgorithm": "SHA256WITHRSA",
                "TemplateArn": ROOT_CA_TEMPLATE,
                "Validity": {"Type": "YEARS", "Value": 3},
            }),
        )
        .await;

    // (the stage, the CA it is read on, the status that CA is put into first)
    let stages: &[(&str, &str, Option<&str>)] = &[
        (
            "a CA that signed its own root certificate",
            signing.as_str(),
            None,
        ),
        ("an active CA", active.as_str(), None),
        ("a disabled CA", active.as_str(), Some("DISABLED")),
        ("an active CA again", active.as_str(), Some("ACTIVE")),
    ];

    for (stage, ca_arn, status) in stages {
        if let Some(status) = status {
            emulator
                .ok(
                    stage,
                    "UpdateCertificateAuthority",
                    &json!({"CertificateAuthorityArn": ca_arn, "Status": status}),
                )
                .await;
        }
        let mut rows = unresolvable_certificate_arns(ca_arn);
        if *ca_arn != active.as_str() {
            // A certificate another authority issued is one this CA holds no record of.
            rows.push(("a certificate another authority issued", leaf.clone()));
        }
        for (row, certificate_arn) in rows {
            let case = format!("{stage}: {row}");
            reports_the_certificate_as_absent(&emulator, &case, ca_arn, &certificate_arn).await;
        }
        // The certificate the active CA did issue is still served in that status.
        emulator
            .ok(stage, "GetCertificate", &read(&active, &leaf))
            .await;
    }
}

/// The ONE certificate a CA without its own certificate can have issued is the root
/// certificate it signs for itself: it is minted asynchronously and then served — because a
/// CA serves what it holds — while any other ARN on that same CA is reported absent, before
/// that issuance as much as after it, because such a CA holds no record of it.
#[tokio::test]
async fn the_root_certificate_a_pending_ca_signs_for_itself_is_minted_then_served() {
    let emulator = Emulator::new();
    let case = "a pending CA signing for itself";
    let arn = created_ca(&emulator, "self-signing-root").await;
    wait_for_the_clock();
    let csr = string(
        &emulator
            .ok(case, "GetCertificateAuthorityCsr", &json!({"CertificateAuthorityArn": arn}))
            .await,
        "Csr",
        case,
    );

    // Before it has signed anything, every certificate ARN on it is reported absent.
    for (row, certificate_arn) in unresolvable_certificate_arns(&arn) {
        let row = format!("{case}: {row}, before it signed anything");
        reports_the_certificate_as_absent(&emulator, &row, &arn, &certificate_arn).await;
    }

    let root_arn = string(
        &emulator
            .ok(
                case,
                "IssueCertificate",
                &json!({
                    "CertificateAuthorityArn": arn,
                    "Csr": blob(&csr),
                    "SigningAlgorithm": "SHA256WITHRSA",
                    "TemplateArn": ROOT_CA_TEMPLATE,
                    "Validity": {"Type": "YEARS", "Value": 3},
                }),
            )
            .await,
        "CertificateArn",
        case,
    );

    // Until that issuance completes, the retry signal is the one that says so.
    let in_progress = emulator
        .refused(
            case,
            "GetCertificate",
            &read(&arn, &root_arn),
            "RequestInProgressException",
        )
        .await;
    assert!(
        error_message(&in_progress, case).contains(&root_arn),
        "case {case:?}: the in-progress refusal is about the certificate being minted"
    );
    wait_for_the_clock();
    // The documented way a root CA is activated reads its own certificate back BEFORE it
    // is imported, so the CA still waits for its certificate here.
    let served = emulator
        .ok(case, "GetCertificate", &read(&arn, &root_arn))
        .await;
    assert!(
        string(&served, "Certificate", case).contains("-----BEGIN CERTIFICATE-----"),
        "case {case:?}: a certificate the CA did issue is served whatever status it is in"
    );

    // Any OTHER ARN on that same CA is still reported absent: the CA holds no record of it.
    for (row, certificate_arn) in unresolvable_certificate_arns(&arn) {
        let row = format!("{case}: {row}, after it signed one");
        reports_the_certificate_as_absent(&emulator, &row, &arn, &certificate_arn).await;
    }
}

/// Taking its own certificate changes nothing about WHICH refusal an ARN the CA holds no
/// record of earns: the read resolves the certificate rather than the authority's lifecycle,
/// so the terminal absent-certificate answer is the same before the CA was given its own
/// certificate and after it.
#[tokio::test]
async fn the_absent_certificate_refusal_is_the_same_before_and_after_the_ca_takes_one() {
    let emulator = Emulator::new();
    let case = "imported";
    let arn = created_ca(&emulator, "imported-root").await;
    wait_for_the_clock();

    let rows = unresolvable_certificate_arns(&arn);
    for (row, certificate_arn) in &rows {
        let row = format!("{case}: {row}, before its certificate");
        reports_the_certificate_as_absent(&emulator, &row, &arn, certificate_arn).await;
    }

    let own = own_ca_certificate(&emulator, case, &arn).await;
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &json!({"CertificateAuthorityArn": arn, "Certificate": blob(&own)}),
        )
        .await;

    for (row, certificate_arn) in &rows {
        let row = format!("{case}: {row}, with its certificate");
        reports_the_certificate_as_absent(&emulator, &row, &arn, certificate_arn).await;
    }
}

/// The `RevocationReason` the revocations below state: the member is required, and which
/// reason it carries is not what any case here is about.
const REVOCATION_REASON: &str = "UNSPECIFIED";

/// A `RevokeCertificate` body: the other operation that names one of a CA's certificates,
/// which names it by the SERIAL the issuing CA allocated rather than by the ARN that carries
/// it.
fn revocation(ca_arn: &str, serial: &str) -> serde_json::Value {
    json!({
        "CertificateAuthorityArn": ca_arn,
        "CertificateSerial": serial,
        "RevocationReason": REVOCATION_REASON,
    })
}

/// Require `RevokeCertificate` to report the absence of the CERTIFICATE, with the same fixed
/// sentence the read answers it with.
async fn revocation_reports_the_certificate_as_absent(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    serial: &str,
) {
    let refused = emulator
        .refused(
            case,
            "RevokeCertificate",
            &revocation(ca_arn, serial),
            "ResourceNotFoundException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message, ABSENT_CERTIFICATE_SENTENCE,
        "case {case:?}: expected the sentence about the certificate, got {message:?}"
    );
}

/// Require `RevokeCertificate` to report the AUTHORITY's state, with the service's sentence
/// for it built out of the CA ARN the request carried.
async fn revocation_reports_the_authority_as_not_in_state(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    serial: &str,
) {
    let refused = emulator
        .refused(
            case,
            "RevokeCertificate",
            &revocation(ca_arn, serial),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message,
        not_ready_sentence(ca_arn),
        "case {case:?}: expected the sentence about the authority, got {message:?}"
    );
}

/// The two operations that name one of a CA's certificates resolve that identity before they
/// judge the authority, so they agree on what is ABSENT: in every status the CA still serves
/// its certificates in, an identity it holds no record of — a certificate ARN for the read, a
/// serial for the revocation — is the terminal absent certificate, and the statuses that reach
/// none of the CA's certificates answer for the authority instead. Where the two differ is
/// the certificate the CA DOES hold: serving it needs no key, so the read answers it, while
/// the revocation that has to sign and publish is refused for the authority in each of these
/// statuses.
///
/// The rows differ along the status the authority rests in (every status its key could not
/// have signed in, the one whose creation has not completed and the one withdrawn from service
/// included), the identity asked about (one the CA holds and three spellings it does not), and
/// the operation asking.
#[tokio::test]
async fn the_read_and_the_revocation_agree_on_which_identity_is_absent() {
    let emulator = Emulator::new();
    let case = "identity precedence";
    let (ca_arn, _own) = active_ca(&emulator, "identity-precedence").await;
    let held = issued_certificate(&emulator, case, &ca_arn, "precedence-leaf").await;
    let held_serial = serial_in(&held, case);
    let served = emulator
        .ok(case, "GetCertificate", &read(&ca_arn, &held))
        .await;

    // (the status, whether the CA still serves its certificates in it): every status the CA's
    // key could not have signed a revocation in, plus the one a deletion withdrew.
    let rows: &[(&str, bool)] = &[
        (STATUS_CREATING, false),
        (STATUS_PENDING_CERTIFICATE, true),
        (STATUS_EXPIRED, true),
        (STATUS_FAILED, true),
        (STATUS_DELETED, false),
    ];
    for (status, serves) in rows {
        let row = format!("a {status} authority");
        force_status(&emulator, &ca_arn, status, &row);

        for (named, certificate_arn) in unresolvable_certificate_arns(&ca_arn) {
            let serial = serial_in(&certificate_arn, &row);
            let read_case = format!("{row}: a read naming {named}");
            let revoke_case = format!("{row}: a revocation naming {named}");
            if *serves {
                reports_the_certificate_as_absent(
                    &emulator,
                    &read_case,
                    &ca_arn,
                    &certificate_arn,
                )
                .await;
                revocation_reports_the_certificate_as_absent(
                    &emulator,
                    &revoke_case,
                    &ca_arn,
                    &serial,
                )
                .await;
            } else {
                reports_the_authority_as_not_in_state(
                    &emulator,
                    &read_case,
                    &ca_arn,
                    &certificate_arn,
                )
                .await;
                revocation_reports_the_authority_as_not_in_state(
                    &emulator,
                    &revoke_case,
                    &ca_arn,
                    &serial,
                )
                .await;
            }
        }

        // The certificate the CA DOES hold: served wherever the CA serves its certificates,
        // and refused for the authority where it serves none — while revoking it, which needs
        // the CA's key, is refused for the authority in every one of these statuses.
        let read_case = format!("{row}: a read of the certificate the authority holds");
        if *serves {
            let again = emulator
                .ok(&read_case, "GetCertificate", &read(&ca_arn, &held))
                .await;
            assert_eq!(
                again, served,
                "case {read_case:?}: expected the stored certificate, served as it was stored, \
                 got {again:?}"
            );
        } else {
            reports_the_authority_as_not_in_state(&emulator, &read_case, &ca_arn, &held).await;
        }
        let revoke_case = format!("{row}: a revocation of the certificate the authority holds");
        revocation_reports_the_authority_as_not_in_state(
            &emulator,
            &revoke_case,
            &ca_arn,
            &held_serial,
        )
        .await;
    }
}

/// How long a poll for a due instant keeps looking. Generous on purpose: it bounds nothing
/// any case asserts, it only stops a wedged emulator from hanging the suite.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before it looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The status `DescribeCertificateAuthority` reports for a CA.
async fn described_status(emulator: &Emulator, ca_arn: &str, case: &str) -> String {
    let described = emulator
        .ok(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": ca_arn}),
        )
        .await;
    string(&described["CertificateAuthority"], "Status", case)
}

/// Read `certificate_arn` back until the issuance the clock owes has come due, which is what a
/// caller of this API does: `GetCertificate` answers `RequestInProgressException` until the
/// certificate the CA minted is retrievable.
async fn served_certificate(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    certificate_arn: &str,
) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = emulator
            .call("GetCertificate", &read(ca_arn, certificate_arn))
            .await;
        if status == 200 {
            return string(&body, "Certificate", case);
        }
        let reported = body
            .get("__type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            reported.contains("RequestInProgressException"),
            "case {case:?}: expected the certificate to be served or still being issued, got \
             {status} {body:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the certificate the CA issued was never served"
        );
        // Looking again for the condition, rather than waiting a fixed time for it.
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// While a private CA's creation has not completed, the authority reaches none of the
/// certificates it could hold, so both operations that name one of them are answered about the
/// AUTHORITY: the sentence built out of the `CertificateAuthorityArn` the request carried,
/// which reads differently for two authorities and the same however the identity was spelled.
///
/// The rows differ along the operation asking (the read by certificate ARN, the revocation by
/// serial), the authority named, and the way the identity names no certificate of it (serials
/// of different lengths and spellings it never allocated, and another authority's certificate
/// ARN). None of those refusals changes anything, which the status read back after them says.
#[tokio::test]
async fn a_creation_that_has_not_completed_is_answered_about_the_authority() {
    let emulator = Emulator::new();
    let first = created_ca(&emulator, "unsettled-first-root").await;
    let second = created_ca(&emulator, "unsettled-second-root").await;
    // The status each CA rests in is written into the store, so the CREATING ->
    // PENDING_CERTIFICATE transition the clock owes cannot settle a row out from under the
    // test.
    force_status(&emulator, &first, STATUS_CREATING, "the first authority");
    force_status(&emulator, &second, STATUS_CREATING, "the second authority");
    assert_ne!(
        not_in_state_to_have_issued_message(&first),
        not_in_state_to_have_issued_message(&second),
        "the sentence carries the CA ARN of the request it answers"
    );

    for (authority, ca_arn, neighbour) in [
        ("the first authority", &first, &second),
        ("the second authority", &second, &first),
    ] {
        let mut rows = unresolvable_certificate_arns(ca_arn);
        rows.push((
            "a certificate ARN under another authority",
            format!("{neighbour}/certificate/0a1b2c3d4e5f60718293a4b5c6d7e8f9"),
        ));
        for (named, certificate_arn) in &rows {
            let case = format!("{authority} still being created, asked about {named}");
            reports_the_authority_as_not_in_state(&emulator, &case, ca_arn, certificate_arn).await;
            revocation_reports_the_authority_as_not_in_state(
                &emulator,
                &case,
                ca_arn,
                &serial_in(certificate_arn, &case),
            )
            .await;
        }

        // None of those refusals moved the authority anywhere.
        let status = described_status(&emulator, ca_arn, authority).await;
        assert_eq!(
            status, STATUS_CREATING,
            "case {authority:?}: a refusal must leave the CA's status alone, got {status:?}"
        );
    }
}

/// Creation completing is what turns the authority's refusal into the certificate's: the same
/// requests that were answered about the AUTHORITY while the CA was still being created are
/// answered about the CERTIFICATE once the CA serves what it holds, and that is the terminal
/// absent-certificate answer in the status that waits for the CA's own certificate as much as
/// in the one that holds it.
///
/// In between is the documented root-CA bring-up, every step of it on a CA that is still
/// waiting for its certificate: the CA signs the certification request it published, the
/// certificate it minted is read back through `GetCertificate`, and importing that certificate
/// is what makes the CA `ACTIVE`.
#[tokio::test]
async fn creation_completing_turns_the_authority_refusal_into_the_absent_certificate() {
    let emulator = Emulator::new();
    let case = "a settling authority";
    let arn = created_ca(&emulator, "settling-root").await;
    force_status(&emulator, &arn, STATUS_CREATING, case);

    let rows = unresolvable_certificate_arns(&arn);
    for (named, certificate_arn) in &rows {
        let row = format!("{case} still being created, asked about {named}");
        reports_the_authority_as_not_in_state(&emulator, &row, &arn, certificate_arn).await;
    }

    // The transition the clock owes, as the store records it: the CA now waits for its own
    // certificate, and serves what it holds.
    force_status(&emulator, &arn, STATUS_PENDING_CERTIFICATE, case);
    for (named, certificate_arn) in &rows {
        let row = format!("{case} waiting for its own certificate, asked about {named}");
        reports_the_certificate_as_absent(&emulator, &row, &arn, certificate_arn).await;
        revocation_reports_the_certificate_as_absent(
            &emulator,
            &row,
            &arn,
            &serial_in(certificate_arn, &row),
        )
        .await;
    }

    // The documented bring-up, on a CA that still waits for its own certificate.
    let own = own_ca_certificate(&emulator, case, &arn).await;
    let published = emulator
        .ok(
            case,
            "GetCertificateAuthorityCsr",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    let issued = emulator
        .ok(
            case,
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": arn,
                "Csr": blob(&string(&published, "Csr", case)),
                "SigningAlgorithm": "SHA256WITHRSA",
                "TemplateArn": ROOT_CA_TEMPLATE,
                "Validity": {"Type": "YEARS", "Value": 3},
            }),
        )
        .await;
    let root_arn = string(&issued, "CertificateArn", case);
    let served = served_certificate(&emulator, case, &arn, &root_arn).await;
    assert!(
        served.contains("-----BEGIN CERTIFICATE-----"),
        "case {case:?}: a certificate the CA did issue is served while it still waits for its \
         own, got {served:?}"
    );
    let still_waiting = described_status(&emulator, &arn, case).await;
    assert_eq!(
        still_waiting, STATUS_PENDING_CERTIFICATE,
        "case {case:?}: reading a certificate back must not activate the CA, got \
         {still_waiting:?}"
    );

    // Taking its own certificate makes the CA ACTIVE and changes neither answer: the
    // certificate it issued is served as it was stored, and an ARN it holds no record of is
    // still the absent certificate.
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &json!({"CertificateAuthorityArn": arn, "Certificate": blob(&own)}),
        )
        .await;
    let activated = described_status(&emulator, &arn, case).await;
    assert_eq!(
        activated, STATUS_ACTIVE,
        "case {case:?}: expected the imported certificate to activate the CA, got {activated:?}"
    );
    let again = served_certificate(&emulator, case, &arn, &root_arn).await;
    assert_eq!(
        again, served,
        "case {case:?}: expected the stored certificate, served as it was stored, got {again:?}"
    );
    for (named, certificate_arn) in &rows {
        let row = format!("{case} holding its own certificate, asked about {named}");
        reports_the_certificate_as_absent(&emulator, &row, &arn, certificate_arn).await;
    }
}

/// Poll `DescribeCertificateAuthority` until the authority reports `status`: a transition the
/// clock owes comes due on the server's clock, so the suite looks again for the condition
/// rather than waiting a fixed time for it.
async fn poll_for_status(emulator: &Emulator, case: &str, ca_arn: &str, status: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = described_status(emulator, ca_arn, case).await;
        if reported == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the authority to report {status:?}, it still reports \
             {reported:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Create a private CA and wait its creation out THROUGH THE API: the status creation settles
/// in is the one a caller observes, so it is polled for and asserted rather than written into
/// the store.
async fn settled_ca(emulator: &Emulator, common_name: &str) -> String {
    let arn = created_ca(emulator, common_name).await;
    poll_for_status(emulator, common_name, &arn, STATUS_PENDING_CERTIFICATE).await;
    arn
}

/// The status a creation settles in is one the authority serves its certificates in, so a
/// caller that waits a creation out and then asks about a certificate nobody ever issued is
/// told that CERTIFICATE is absent — the terminal answer — instead of being told to keep
/// waiting for an authority that is already as ready as creation makes it. Asking changes
/// nothing about the authority.
///
/// Every status here is reached through the API alone, so what the clock settles a brand-new
/// private CA into is part of what this case asserts. The rows differ along the way the
/// identity fails to resolve, the operation asking, and the authority asked.
#[tokio::test]
async fn a_creation_the_clock_settled_answers_for_the_certificate_it_never_issued() {
    let emulator = Emulator::new();
    let first = settled_ca(&emulator, "settled-first-root").await;
    let second = settled_ca(&emulator, "settled-second-root").await;

    for (authority, ca_arn, neighbour) in [
        ("the first authority", &first, &second),
        ("the second authority", &second, &first),
    ] {
        let mut rows = unresolvable_certificate_arns(ca_arn);
        rows.push((
            "a certificate ARN under the neighbouring authority",
            format!("{neighbour}/certificate/0a1b2c3d4e5f60718293a4b5c6d7e8f9"),
        ));
        for (named, certificate_arn) in &rows {
            let case = format!("{authority}, creation settled, asked about {named}");
            reports_the_certificate_as_absent(&emulator, &case, ca_arn, certificate_arn).await;
            revocation_reports_the_certificate_as_absent(
                &emulator,
                &case,
                ca_arn,
                &serial_in(certificate_arn, &case),
            )
            .await;
        }

        // Neither refusal moved the authority anywhere: a report stays a report.
        let status = described_status(&emulator, ca_arn, authority).await;
        assert_eq!(
            status, STATUS_PENDING_CERTIFICATE,
            "case {authority:?}: a refusal must leave the authority's status alone, got \
             {status:?}"
        );
    }
}

/// The authority's own status is the answer exactly where the AUTHORITY is what stands in the
/// way, and resolving the certificate first takes none of that away: an issuance signs with the
/// certificate a settled creation is still waiting for, and a deletion withdraws the authority
/// from every certificate it holds until a restore puts it back — after which the same requests
/// are answered about the certificate again.
///
/// Each status is reached through the operation that reaches it, so no case here depends on a
/// status written into the store.
#[tokio::test]
async fn the_authority_answers_where_the_authority_is_what_stands_in_the_way() {
    let emulator = Emulator::new();
    let ca_arn = settled_ca(&emulator, "guarded-root").await;
    let rows = unresolvable_certificate_arns(&ca_arn);

    // An issuance is about the AUTHORITY: it signs with the certificate this one is still
    // waiting for, so the refusal is the one about the authority's state.
    let case = "an issuance on an authority waiting for its own certificate";
    let refused = emulator
        .refused(
            case,
            "IssueCertificate",
            &json!({
                "CertificateAuthorityArn": ca_arn,
                "Csr": blob(&csr_pem("an-end-entity")),
                "SigningAlgorithm": "SHA256WITHRSA",
                "Validity": {"Type": "DAYS", "Value": 30},
            }),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message, ISSUANCE_INVALID_STATE_MESSAGE,
        "case {case:?}: expected the sentence about the authority's state, got {message:?}"
    );

    // A deletion withdraws the authority from service, so every certificate it could hold is
    // out of reach and the question can only be about the authority.
    let case = "a withdrawn authority";
    emulator
        .ok(
            case,
            "DeleteCertificateAuthority",
            &json!({"CertificateAuthorityArn": ca_arn, "PermanentDeletionTimeInDays": 7}),
        )
        .await;
    let withdrawn = described_status(&emulator, &ca_arn, case).await;
    assert_eq!(
        withdrawn, STATUS_DELETED,
        "case {case:?}: expected the deletion to withdraw the authority, got {withdrawn:?}"
    );
    for (named, certificate_arn) in &rows {
        let row = format!("{case}, asked about {named}");
        reports_the_authority_as_not_in_state(&emulator, &row, &ca_arn, certificate_arn).await;
        revocation_reports_the_authority_as_not_in_state(
            &emulator,
            &row,
            &ca_arn,
            &serial_in(certificate_arn, &row),
        )
        .await;
    }

    // The restore puts the authority back in the status the deletion took it from — not back
    // into being created — and the same requests are answered about the CERTIFICATE once more.
    let case = "a restored authority";
    emulator
        .ok(
            case,
            "RestoreCertificateAuthority",
            &json!({"CertificateAuthorityArn": ca_arn}),
        )
        .await;
    let restored = described_status(&emulator, &ca_arn, case).await;
    assert_eq!(
        restored, STATUS_PENDING_CERTIFICATE,
        "case {case:?}: expected the restore to put the authority back where the deletion \
         found it, got {restored:?}"
    );
    for (named, certificate_arn) in &rows {
        let row = format!("{case}, asked about {named}");
        reports_the_certificate_as_absent(&emulator, &row, &ca_arn, certificate_arn).await;
        revocation_reports_the_certificate_as_absent(
            &emulator,
            &row,
            &ca_arn,
            &serial_in(certificate_arn, &row),
        )
        .await;
    }
}

// ---------------------------------------------------------------------------
// The certificate a private CA holds of its OWN, read by
// `GetCertificateAuthorityCertificate`, under the same rule: the authority's status is
// judged before the certificate it stores is reached for.
// ---------------------------------------------------------------------------

/// A `GetCertificateAuthorityCertificate` body.
fn own_certificate_read(ca_arn: &str) -> serde_json::Value {
    json!({"CertificateAuthorityArn": ca_arn})
}

/// A `CreateCertificateAuthorityAuditReport` body: the report a CA makes about the
/// certificates it issued, which is out of reach in the same statuses.
fn audit_report_request(ca_arn: &str) -> serde_json::Value {
    json!({
        "CertificateAuthorityArn": ca_arn,
        "S3BucketName": "an-audit-bucket",
        "AuditReportResponseFormat": "JSON",
    })
}

/// The whole sentence Amazon Web Services Private CA refuses a read of the certificate a CA
/// holds of its own with, when the authority has none to answer with: fixed text around the
/// `CertificateAuthorityArn` the request carried, which is the only value in it.
///
/// Written out here rather than read off the service's own helper, so a change to either has
/// to be made in both.
fn no_own_certificate_sentence(ca_arn: &str) -> String {
    format!(
        "The certificate authority {ca_arn} is not in the correct state to have a \
         certificate signing request."
    )
}

/// A private CA driven all the way to ACTIVE through the wire, answering its ARN, the CA
/// certificate it took and the chain presented with that certificate.
///
/// `signer` is the authority whose key issues the CA's certificate: a ROOT CA takes the
/// certificate it signed for itself and no chain at all, while a SUBORDINATE CA takes the
/// certificate an authority above it issued, together with that authority's chain. Creation
/// is waited out by polling for the status it settles in, never for a span of time.
async fn activated_ca(
    emulator: &Emulator,
    case: &str,
    label: &str,
    signer: Option<&Authority>,
) -> (String, String, Option<String>) {
    let arn = match signer {
        None => settled_ca(emulator, label).await,
        Some(_) => {
            let created = emulator
                .ok(case, "CreateCertificateAuthority", &subordinate_ca_request(label))
                .await;
            let arn = string(&created, "CertificateAuthorityArn", case);
            poll_for_status(emulator, case, &arn, STATUS_PENDING_CERTIFICATE).await;
            arn
        }
    };
    let (certificate, chain) = match signer {
        None => (own_ca_certificate(emulator, case, &arn).await, None),
        Some(signer) => {
            let csr = string(
                &emulator
                    .ok(
                        case,
                        "GetCertificateAuthorityCsr",
                        &json!({"CertificateAuthorityArn": arn}),
                    )
                    .await,
                "Csr",
                case,
            );
            (signer.certificate_for(&csr), Some(signer.chain()))
        }
    };
    let mut body = json!({"CertificateAuthorityArn": arn, "Certificate": blob(&certificate)});
    if let Some(chain) = &chain {
        body["CertificateChain"] = blob(chain);
    }
    emulator
        .ok(case, "ImportCertificateAuthorityCertificate", &body)
        .await;
    (arn, certificate, chain)
}

/// Require the read of the CA's own certificate to be refused for the AUTHORITY's state,
/// with the service's sentence for it built out of the CA ARN the request carried.
async fn reports_no_certificate_of_its_own(emulator: &Emulator, case: &str, ca_arn: &str) {
    let refused = emulator
        .refused(
            case,
            "GetCertificateAuthorityCertificate",
            &own_certificate_read(ca_arn),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message,
        no_own_certificate_sentence(ca_arn),
        "case {case:?}: expected the sentence about the authority, got {message:?}"
    );
    assert_eq!(
        message,
        not_in_state_to_have_ca_certificate_message(ca_arn),
        "case {case:?}: the service's helper has to spell that same sentence, got {message:?}"
    );
}

/// The state refusal of a CA-certificate read is fixed text with ONE value interpolated — the
/// CA ARN — so it reads differently for two authorities and the same for one.
#[test]
fn the_own_certificate_state_sentence_interpolates_only_the_authority_arn() {
    let arns = [
        "arn:aws:acm-pca:eu-west-1:000000000000:certificate-authority/\
         66666666-7777-4888-8999-aaaaaaaaaaaa",
        "arn:aws:acm-pca:us-east-1:123456789012:certificate-authority/short-id",
    ];
    for arn in arns {
        let message = not_in_state_to_have_ca_certificate_message(arn);
        assert_eq!(
            message,
            no_own_certificate_sentence(arn),
            "case {arn:?}: expected the service's state sentence, got {message:?}"
        );
        assert!(
            message.contains(arn),
            "case {arn:?}: the sentence carries the CA ARN of the request it answers, got \
             {message:?}"
        );
    }
    assert_ne!(
        not_in_state_to_have_ca_certificate_message(arns[0]),
        not_in_state_to_have_ca_certificate_message(arns[1]),
        "the sentence carries the CA ARN of the request it answers"
    );
}

/// Every `CertificateAuthorityStatus` a private CA can rest in, against what a read of the
/// certificate it holds of its OWN answers there: the stored certificate — and the chain it
/// was activated with, byte for byte — in every status the authority serves what it holds in,
/// and the refusal about the AUTHORITY in the statuses that reach none of its certificates,
/// where the CA holds that certificate just the same.
///
/// The rows differ along the two things the answer is built out of: the status the authority
/// rests in ([`READS_BY_STATUS`], the whole enum), and whether the CA was activated with a
/// chain above its certificate or signed that certificate for itself and has none.
#[tokio::test]
async fn which_statuses_serve_the_certificate_the_authority_holds_of_its_own() {
    let emulator = Emulator::new();
    let signer = Authority::new("own-certificate-signer");
    let (root, root_certificate, _) =
        activated_ca(&emulator, "a root authority", "own-certificate-root", None).await;
    let (subordinate, subordinate_certificate, chain) = activated_ca(
        &emulator,
        "a subordinate authority",
        "own-certificate-subordinate",
        Some(&signer),
    )
    .await;
    let chain = chain.expect("a subordinate CA is activated with the chain above it");

    // What each authority answers while it is ACTIVE: the certificate it took, and the chain
    // presented with it — "If this is a root CA, the value will be null"
    // (`GetCertificateAuthorityCertificateResponse$CertificateChain`).
    let case = "a root authority, ACTIVE";
    let root_served = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&root))
        .await;
    assert_eq!(
        certificate_der(&string(&root_served, "Certificate", case), case),
        certificate_der(&root_certificate, case),
        "case {case:?}: expected the certificate the CA took, got {root_served:?}"
    );
    assert_eq!(
        root_served.get("CertificateChain").and_then(Value::as_str),
        None,
        "case {case:?}: a root CA was activated with no chain, got {root_served:?}"
    );
    let case = "a subordinate authority, ACTIVE";
    let subordinate_served = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&subordinate))
        .await;
    assert_eq!(
        certificate_der(&string(&subordinate_served, "Certificate", case), case),
        certificate_der(&subordinate_certificate, case),
        "case {case:?}: expected the certificate the CA took, got {subordinate_served:?}"
    );
    let served_chain = string(&subordinate_served, "CertificateChain", case);
    assert_eq!(
        certificate_der(&served_chain, case),
        certificate_der(&chain, case),
        "case {case:?}: expected the chain the CA was activated with, got {served_chain:?}"
    );

    for (authority, arn, served) in [
        ("a root authority", &root, &root_served),
        ("a subordinate authority", &subordinate, &subordinate_served),
    ] {
        for (status, serves) in READS_BY_STATUS {
            let case = format!("{authority} resting in {status}");
            force_status(&emulator, arn, status, &case);
            if *serves {
                let answer = emulator
                    .ok(&case, "GetCertificateAuthorityCertificate", &own_certificate_read(arn))
                    .await;
                assert_eq!(
                    &answer, served,
                    "case {case:?}: expected the certificate the CA holds, served as it was \
                     stored, got {answer:?}"
                );
            } else {
                reports_no_certificate_of_its_own(&emulator, &case, arn).await;
            }
        }
    }
}

/// A CA that has not been given a certificate of its own has none to answer with, in every
/// stage before it takes one: while its creation has not completed, and once creation has
/// settled and it is waiting for the certificate its published request asks for. Asking
/// changes nothing — the stage is the same on the next call, and a certificate imported
/// afterwards is served.
#[tokio::test]
async fn an_authority_that_holds_no_certificate_of_its_own_answers_none() {
    let emulator = Emulator::new();
    let creating = created_ca(&emulator, "no-own-certificate-creating").await;
    force_status(&emulator, &creating, STATUS_CREATING, "a creation still in progress");
    let settled = settled_ca(&emulator, "no-own-certificate-pending").await;

    for (stage, arn) in [
        ("a CA whose creation has not completed", &creating),
        ("a CA waiting for the certificate it published a request for", &settled),
    ] {
        reports_no_certificate_of_its_own(&emulator, stage, arn).await;
        // Reading it again answers the same: the read moved nothing.
        reports_no_certificate_of_its_own(&emulator, &format!("{stage}, asked again"), arn).await;
    }

    // And the CA that was only waiting serves the certificate as soon as it is given one,
    // which is what says the refusal above was about the state and not about the ARN.
    let case = "the CA that was waiting, once it holds its certificate";
    let certificate = own_ca_certificate(&emulator, case, &settled).await;
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &json!({"CertificateAuthorityArn": settled, "Certificate": blob(&certificate)}),
        )
        .await;
    let served = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&settled))
        .await;
    assert_eq!(
        certificate_der(&string(&served, "Certificate", case), case),
        certificate_der(&certificate, case),
        "case {case:?}: expected the certificate just imported, got {served:?}"
    );
}

/// A deletion withdraws a private CA from service: the certificate it holds of its own is out
/// of reach while the restoration window runs, as every other certificate it holds is, and the
/// report it makes about the certificates it issued is too. A restore puts the authority back
/// and the same read answers exactly what it answered before the deletion — the stored
/// certificate was never touched.
///
/// Every status here is reached THROUGH THE API — created, polled for, disabled, deleted,
/// restored — so what a caller observes is what is asserted.
#[tokio::test]
async fn a_deletion_withdraws_the_certificate_the_authority_holds_of_its_own() {
    let emulator = Emulator::new();
    let case = "an authority a deletion withdraws";
    let signer = Authority::new("withdrawn-signer");
    let (arn, _certificate, _chain) =
        activated_ca(&emulator, case, "withdrawn-subordinate", Some(&signer)).await;
    let served = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&arn))
        .await;

    // DISABLED is a status a deletion is allowed from, and one the CA still serves what it
    // holds in: the same answer, before anything is withdrawn.
    let case = "an authority disabled before the deletion";
    emulator
        .ok(
            case,
            "UpdateCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn, "Status": STATUS_DISABLED}),
        )
        .await;
    let disabled = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&arn))
        .await;
    assert_eq!(
        disabled, served,
        "case {case:?}: a disabled CA still serves the certificate it holds, got {disabled:?}"
    );

    let case = "an authority withdrawn by its deletion";
    emulator
        .ok(
            case,
            "DeleteCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn, "PermanentDeletionTimeInDays": 7}),
        )
        .await;
    let withdrawn = described_status(&emulator, &arn, case).await;
    assert_eq!(
        withdrawn, STATUS_DELETED,
        "case {case:?}: expected the deletion to withdraw the authority, got {withdrawn:?}"
    );
    reports_no_certificate_of_its_own(&emulator, case, &arn).await;
    // The other reads of what the CA holds agree, and so does the report it makes about the
    // certificates it issued.
    let refused = emulator
        .refused(
            case,
            "CreateCertificateAuthorityAuditReport",
            &audit_report_request(&arn),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message,
        not_in_state_to_have_issued_message(&arn),
        "case {case:?}: expected the sentence about the authority, got {message:?}"
    );
    let refused = emulator
        .refused(
            case,
            "GetCertificateAuthorityCsr",
            &json!({"CertificateAuthorityArn": arn}),
            "InvalidStateException",
        )
        .await;
    assert!(
        error_message(&refused, case).contains(&arn),
        "case {case:?}: the CSR reader refuses a withdrawn authority too, naming it"
    );

    // Restored, the authority is back where the deletion found it and serves what it held,
    // byte for byte: nothing the refusals above answered consumed anything.
    let case = "an authority restored inside its window";
    emulator
        .ok(
            case,
            "RestoreCertificateAuthority",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    let restored_status = described_status(&emulator, &arn, case).await;
    assert_eq!(
        restored_status, STATUS_DISABLED,
        "case {case:?}: expected the restore to put the authority back where the deletion \
         found it, got {restored_status:?}"
    );
    let restored = emulator
        .ok(case, "GetCertificateAuthorityCertificate", &own_certificate_read(&arn))
        .await;
    assert_eq!(
        restored, served,
        "case {case:?}: a restored CA serves the certificate it held, got {restored:?}"
    );
}
