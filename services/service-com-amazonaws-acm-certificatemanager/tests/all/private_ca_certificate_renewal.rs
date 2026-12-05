// SPDX-License-Identifier: CC0-1.0

//! Managed renewal of a certificate an ACM Private CA issued, end to end over the wire:
//! ACM's `POST /` with `X-Amz-Target: CertificateManager.<Op>` beside ACM Private CA's own
//! `ACMPrivateCA.<Op>`, both mounted on ONE engine exactly as `core/router` assembles them.
//!
//! RULES under test:
//!
//! 1. A renewal REISSUES the certificate: the authority that issued it signs a new one, so
//!    once the renewal completes the certificate reports a different `Serial`, a later
//!    validity window and the material the authority just signed — and that certificate is
//!    one the issuing authority itself serves. "Renews an eligible ACM certificate"
//!    (`RenewCertificate` doc) with `RenewalSummary$RenewalStatus` reporting how far it
//!    got; a status that moved with nothing reissued would be a success for work nothing
//!    did.
//! 2. Which certificates are eligible is `RenewalEligibility`: "only exported private
//!    certificates can be renewed with the RenewCertificate command"
//!    (`CertificateDetail$RenewalEligibility` doc). The two classes outside that set are
//!    refused with DIFFERENT sentences, because they have different remedies — a private
//!    certificate that has not been exported becomes renewable as soon as it is, a public
//!    or imported one never does.
//! 3. A constraint violation at a `@sensitive` member states the POSITION alone, with
//!    nothing standing in for the value: the request carried a value there, so neither the
//!    value nor a `null` placeholder belongs in the sentence.
//! 4. `CertificateOptions` members that configure ACM's own PUBLIC issuance are not
//!    supported for the `PRIVATE` certificate type, so a `RequestCertificate` naming one
//!    beside a `CertificateAuthorityArn` is refused before any certificate exists.
//!
//! The tables span what each rule generalises over: the `KeyAlgorithm` of the key pair the
//! renewal mints, the name shapes of an ineligible certificate and both of its classes,
//! every passphrase length past each published bound of `PassphraseBlob`, and every shape
//! of a public-only `Options` payload beside the two a private request may carry.
//!
//! Nothing here asserts on the wall clock: the owed transitions are materialised by moving
//! the instants the emulator itself stored, and the private-CA side is polled for the
//! condition each step waits on.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_acm_certificatemanager::state::ComAmazonawsAcmCertificatemanagerState;

use crate::certificate_import::{generate, import, import_body, Blueprint};
use crate::certificate_lifecycle::{describe, error_code, error_message, router};
use crate::certificate_validation_state_machine::make_validation_due_now;
use crate::private_ca_certificate_issuance::Emulator;

/// The `@length` bounds `ExportCertificate.Passphrase` is published with
/// (`smithy_query(query="shape", shape="com.amazonaws.acm#PassphraseBlob")`:
/// `blob @sensitive @length(min=4, max=128)`).
const PASSPHRASE_MIN: usize = 4;
const PASSPHRASE_MAX: usize = 128;

/// `RenewCertificate` for `arn`, as `(status, body)`.
async fn renew(emulator: &Emulator, arn: &str) -> (u16, Value) {
    emulator
        .acm("RenewCertificate", &json!({ "CertificateArn": arn }))
        .await
}

/// `GetCertificate`'s `Certificate` for `arn`, failing the test on any error.
async fn certificate_body(emulator: &Emulator, case: &str, arn: &str) -> String {
    let (status, response) = emulator
        .acm("GetCertificate", &json!({ "CertificateArn": arn }))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCertificate must answer 200, got {status} {response}"
    );
    Emulator::member(case, &response, "Certificate")
}

/// Move the completion of every stored renewal an hour out, so a test can read the record
/// while the renewal is still owed.
///
/// This writes only the due instant the emulator itself stores; the renewal is still
/// applied by the service's own `materialize_due` on the next call, exactly as in
/// production.
///
/// Visible to the suites beside this one for the reason this suite's own header states:
/// reading a renewal that is still OWED means moving the instant the emulator stored, never
/// racing the span it chose — a read that lost that race takes the settled renewal instead,
/// which is a different case. A suite that writes its own copy of this drifts from the rest.
pub(crate) fn hold_renewals(engine: &Arc<engine::InMemoryEngine>) {
    move_renewals(engine, SystemTime::now() + Duration::from_secs(3600));
}

/// Move the completion of every stored renewal into the past, so the next request
/// materialises it — the same seam as [`hold_renewals`], in the other direction.
fn complete_renewals_now(engine: &Arc<engine::InMemoryEngine>) {
    move_renewals(engine, SystemTime::now() - Duration::from_millis(1));
}

fn move_renewals(engine: &Arc<engine::InMemoryEngine>, due: SystemTime) {
    let store = engine.state::<ComAmazonawsAcmCertificatemanagerState>();
    let mut store = store.lock();
    for certificate in store.certificates.values_mut() {
        if let Some(renewal) = certificate.renewal.as_mut() {
            if renewal.due_at.is_some() {
                renewal.due_at = Some(due);
            }
        }
    }
}

/// A string member of a described certificate, failing the test when it is absent.
fn reported(case: &str, detail: &Value, member: &str) -> String {
    detail[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the certificate carried no {member}: {detail}"))
        .to_string()
}

/// The certificate the CA `ca_arn` holds under `serial`, read back through that CA's own
/// `GetCertificate` with the suite harness's poll loop — the CA completes an issuance on
/// the clock, so the read is repeated until it serves it.
async fn certificate_held_by_the_ca(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    serial: &str,
) -> String {
    let certificate_arn = format!("{ca_arn}/certificate/{serial}");
    emulator
        .poll_issued_certificate(case, ca_arn, &certificate_arn)
        .await
}

/// RULE 1 and 2: a private certificate is renewable only once it has been exported, and the
/// renewal that follows REISSUES it — a new serial, a later validity window, new material,
/// and that material is the certificate the issuing authority itself holds.
#[tokio::test]
async fn renewing_an_exported_private_certificate_reissues_it_through_its_authority() {
    // The rows span the `KeyAlgorithm` of the key pair ACM mints for the certificate, and
    // therefore of the pair the renewal mints again: one from each family the provider
    // offers.
    let cases: &[(&str, &str, &str)] = &[
        ("RSA_2048", "RSA_2048", "rsa.renewal.private.example.com"),
        (
            "EC_prime256v1",
            "EC_prime256v1",
            "ec.renewal.private.example.com",
        ),
    ];

    let emulator = Emulator::new();
    let (ca_arn, _ca_certificate) = emulator
        .active_root_ca("fixture", "renewal-ca.example.com", "GENERAL_PURPOSE")
        .await;

    for (case, key_algorithm, domain_name) in cases {
        let arn = emulator
            .request_certificate(
                case,
                &json!({
                    "DomainName": domain_name,
                    "CertificateAuthorityArn": &ca_arn,
                    "KeyAlgorithm": key_algorithm,
                }),
            )
            .await;
        make_validation_due_now(&emulator.engine);

        // Issued by the private CA, and not renewable yet: nothing has been exported, so
        // no copy of it exists outside ACM.
        let issued = describe(&emulator.router, &arn).await;
        assert_eq!(
            (
                issued["Status"].as_str(),
                issued["Type"].as_str(),
                issued["RenewalEligibility"].as_str(),
            ),
            (Some("ISSUED"), Some("PRIVATE"), Some("INELIGIBLE")),
            "case {case:?}: a private certificate that was never exported is ineligible, \
             got {issued}"
        );
        let (status, response) = renew(&emulator, &arn).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: an ineligible certificate is refused, got {status} {response}"
        );
        assert_eq!(
            error_message(&response),
            format!(
                "Certificate ARN {arn} has not been exported so it is not eligible for the \
                 Renew Certificate API."
            ),
            "case {case:?}: expected the not-exported sentence, got {response}"
        );
        assert!(
            describe(&emulator.router, &arn).await["RenewalSummary"].is_null(),
            "case {case:?}: a refused renewal records none"
        );

        // The export is what makes it eligible.
        let (status, exported) = emulator.export(&arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a private certificate exports, got {status} {exported}"
        );
        let before = describe(&emulator.router, &arn).await;
        assert_eq!(
            before["RenewalEligibility"].as_str(),
            Some("ELIGIBLE"),
            "case {case:?}: an exported private certificate is eligible, got {before}"
        );
        let serial_before = reported(case, &before, "Serial");
        let not_after_before = before["NotAfter"].as_f64().unwrap_or_default();
        let body_before = certificate_body(&emulator, case, &arn).await;
        assert_eq!(
            Emulator::member(case, &exported, "Certificate"),
            body_before,
            "case {case:?}: the export hands out the certificate the record holds"
        );

        // The renewal is accepted and owed: while it is owed the record still reports the
        // certificate it has, so a caller that renews and reads straight back sees the
        // renewal running rather than a certificate that silently changed.
        let (status, response) = renew(&emulator, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: renewing an eligible certificate must succeed, got {status} \
             {response}"
        );
        hold_renewals(&emulator.engine);
        let running = describe(&emulator.router, &arn).await;
        assert_eq!(
            (
                running["RenewalSummary"]["RenewalStatus"].as_str(),
                running["Serial"].as_str(),
            ),
            (Some("PENDING_AUTO_RENEWAL"), Some(serial_before.as_str())),
            "case {case:?}: a renewal that is still owed has reissued nothing yet, got \
             {running}"
        );

        // Once it falls due the certificate is REISSUED: a different serial, a later
        // validity window, and material the issuing authority signed.
        complete_renewals_now(&emulator.engine);
        let renewed = describe(&emulator.router, &arn).await;
        assert_eq!(
            renewed["RenewalSummary"]["RenewalStatus"].as_str(),
            Some("SUCCESS"),
            "case {case:?}: the renewal completed, got {renewed}"
        );
        assert!(
            renewed["RenewalSummary"]["RenewalStatusReason"].is_null(),
            "case {case:?}: a renewal that succeeded reports no reason, got {renewed}"
        );
        let serial_after = reported(case, &renewed, "Serial");
        assert_ne!(
            serial_after, serial_before,
            "case {case:?}: the reissued certificate carries its own serial, kept \
             {serial_before:?}"
        );
        let not_after_after = renewed["NotAfter"].as_f64().unwrap_or_default();
        // A certificate's validity is stated to the second (RFC 5280 section 4.1.2.5), so a
        // renewal that completes inside the same second as the issuance it replaces carries
        // the same instants: what the window may never do is move BACKWARDS, and the serial
        // and the material above are what show the certificate itself was replaced.
        assert!(
            not_after_after >= not_after_before,
            "case {case:?}: the reissued certificate's window is never earlier than the one \
             it replaced, was {not_after_before} and is now {not_after_after}"
        );
        assert!(
            renewed["NotBefore"].as_f64().unwrap_or_default()
                >= before["NotBefore"].as_f64().unwrap_or_default(),
            "case {case:?}: the reissued certificate's window opens no earlier than the one \
             it replaced, got {renewed}"
        );
        let body_after = certificate_body(&emulator, case, &arn).await;
        assert_ne!(
            body_after, body_before,
            "case {case:?}: the reissued certificate is not the one it replaced"
        );

        // BACKED: the reissued certificate is one the issuing authority holds under that
        // very serial, served by ACM Private CA's own read.
        let held = certificate_held_by_the_ca(&emulator, case, &ca_arn, &serial_after).await;
        assert_eq!(
            held, body_after,
            "case {case:?}: the certificate ACM reports is the one its CA signed"
        );

        // And the export hands out the reissued material, which is still eligible for a
        // further renewal.
        let (status, exported) = emulator.export(&arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the reissued certificate exports, got {status} {exported}"
        );
        assert_eq!(
            Emulator::member(case, &exported, "Certificate"),
            body_after,
            "case {case:?}: the export hands out the reissued certificate"
        );
        assert_eq!(
            describe(&emulator.router, &arn).await["RenewalEligibility"].as_str(),
            Some("ELIGIBLE"),
            "case {case:?}: an exported private certificate stays eligible after a renewal"
        );
    }
}

/// RULE 2, both classes: the renewal refusal names WHY the certificate is ineligible, so a
/// private certificate that has not been exported and a certificate ACM never renews at all
/// carry different sentences.
#[tokio::test]
async fn an_ineligible_certificate_is_refused_with_the_sentence_of_its_class() {
    let emulator = Emulator::new();
    let (ca_arn, _ca_certificate) = emulator
        .active_root_ca("fixture", "ineligible-ca.example.com", "GENERAL_PURPOSE")
        .await;

    // Private certificates, spanning the name shapes one can cover: a plain name, a
    // wildcard beside its apex, and a deep label with a subject alternative name.
    let private_names: &[(&str, &[&str])] = &[
        ("one plain name", &["plain.ineligible.example.com"]),
        (
            "a wildcard and its apex",
            &["*.wild.ineligible.example.com", "wild.ineligible.example.com"],
        ),
        (
            "a deep label with an alternative name",
            &[
                "deep.label.ineligible.example.net",
                "alt.deep.label.ineligible.example.net",
            ],
        ),
    ];
    for (case, names) in private_names {
        let (domain_name, alternative_names) = names.split_first().expect("a row names a domain");
        let mut body = json!({
            "DomainName": domain_name,
            "CertificateAuthorityArn": &ca_arn,
            // An elliptic-curve key pair, because what this table varies is the NAME set:
            // the algorithm is spanned by the renewal table above, and the cheapest pair
            // keeps this suite's cost down.
            "KeyAlgorithm": "EC_prime256v1",
        });
        if !alternative_names.is_empty() {
            body["SubjectAlternativeNames"] = json!(alternative_names);
        }
        let arn = emulator.request_certificate(case, &body).await;
        make_validation_due_now(&emulator.engine);
        let detail = describe(&emulator.router, &arn).await;
        assert_eq!(
            (detail["Type"].as_str(), detail["Status"].as_str()),
            (Some("PRIVATE"), Some("ISSUED")),
            "case {case:?}: the row must be an issued private certificate, got {detail}"
        );

        let (status, response) = renew(&emulator, &arn).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        assert_eq!(
            error_message(&response),
            format!(
                "Certificate ARN {arn} has not been exported so it is not eligible for the \
                 Renew Certificate API."
            ),
            "case {case:?}: a private certificate that was never exported is told to export \
             it first, got {response}"
        );
    }

    // The other class: a certificate whose material came from outside ACM is one this API
    // never renews, whatever it covers.
    let router = router();
    let imported_names: &[(&str, &str)] = &[
        ("an imported certificate", "imported.ineligible.example.com"),
        (
            "an imported certificate under another name",
            "other.imported.ineligible.example.net",
        ),
    ];
    for (case, common_name) in imported_names {
        let generated = generate(&Blueprint {
            common_name: Some(common_name),
            ..Blueprint::default()
        });
        let arn = import(&router, case, &import_body(&generated)).await;
        let detail = describe(&router, &arn).await;
        assert_eq!(
            (detail["Type"].as_str(), detail["Status"].as_str()),
            (Some("IMPORTED"), Some("ISSUED")),
            "case {case:?}: the row must be an issued imported certificate, got {detail}"
        );

        let (status, response) = crate::certificate_lifecycle::call(
            &router,
            "RenewCertificate",
            &json!({ "CertificateArn": &arn }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        assert_eq!(
            error_message(&response),
            format!(
                "Certificate ARN {arn} is for a public or imported certificate and not \
                 eligible for the Renew Certificate API"
            ),
            "case {case:?}: a certificate ACM never renews carries the other sentence, got \
             {response}"
        );
    }
}

/// RULE 3: a violation at a `@sensitive` member states the position alone — `Value at
/// '<member>'`, with nothing between `Value` and `at` — and never the value or a `null`
/// standing in for it.
#[tokio::test]
async fn a_sensitive_members_violation_states_its_position_without_a_placeholder() {
    let router = router();
    // The walk refuses the request before any store is read, so the ARN only has to be one
    // the member's `@pattern` admits.
    let arn = format!(
        "arn:aws:acm:{}:{}:certificate/11111111-2222-3333-4444-555555555555",
        crate::certificate_lifecycle::REGION,
        crate::certificate_lifecycle::ACCOUNT,
    );

    // Each row: the passphrase length, and the bound it breaks — every length past each
    // published bound, including the bound itself, which is admitted.
    let refused: &[(usize, String)] = &[
        (
            0,
            format!("Member must have length greater than or equal to {PASSPHRASE_MIN}"),
        ),
        (
            1,
            format!("Member must have length greater than or equal to {PASSPHRASE_MIN}"),
        ),
        (
            PASSPHRASE_MIN - 1,
            format!("Member must have length greater than or equal to {PASSPHRASE_MIN}"),
        ),
        (
            PASSPHRASE_MAX + 1,
            format!("Member must have length less than or equal to {PASSPHRASE_MAX}"),
        ),
        (
            PASSPHRASE_MAX * 2,
            format!("Member must have length less than or equal to {PASSPHRASE_MAX}"),
        ),
    ];

    for (length, requirement) in refused {
        let case = format!("a {length}-byte passphrase");
        let (status, response) = export_on(&router, &arn, &vec![b'p'; *length]).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message,
            format!(
                "1 validation error detected: Value at 'passphrase' failed to satisfy \
                 constraint: {requirement}"
            ),
            "case {case:?}: expected the position stated alone, got {message:?}"
        );
        assert!(
            !message.contains("null"),
            "case {case:?}: a withheld value is not reported as null, got {message:?}"
        );
        assert!(
            !message.contains(&format!("'{}'", "p".repeat(*length))),
            "case {case:?}: a sensitive value is never echoed, got {message:?}"
        );
    }

    // Each published bound itself is admitted, so the refusal a request carrying one gets
    // is the certificate's rather than the constraint's.
    for length in [PASSPHRASE_MIN, PASSPHRASE_MAX] {
        let case = format!("a {length}-byte passphrase, a bound the model admits");
        let (status, response) = export_on(&router, &arn, &vec![b'p'; length]).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: a passphrase inside the range reaches the store, got {status} \
             {response}"
        );
        assert_eq!(
            error_message(&response),
            format!("Could not find certificate {arn}."),
            "case {case:?}: expected the lookup miss, got {response}"
        );
    }
}

/// RULE 4: an `Options` payload whose members configure ACM's own public issuance is not
/// supported for a `PRIVATE` certificate, so the request is refused and nothing is created;
/// the members a private request may carry are served.
#[tokio::test]
async fn public_only_options_are_not_supported_for_a_private_certificate() {
    const REFUSAL: &str = "One or more of the options specified in the request are not supported \
                           for PRIVATE certificate types.";

    let emulator = Emulator::new();
    let (ca_arn, _ca_certificate) = emulator
        .active_root_ca("fixture", "options-ca.example.com", "GENERAL_PURPOSE")
        .await;

    // Each row: what it is, the `Options` payload, and whether a private request may carry
    // it. The payloads span both public-only members of `CertificateOptions`, each at both
    // of its modelled values, the two together, and the one member that is not public-only
    // (`ValidationMethod`, "the domain validation method for the certificate").
    let cases: &[(&str, Value, bool)] = &[
        ("the export opt-in, enabled", json!({ "Export": "ENABLED" }), false),
        ("the export opt-in, disabled", json!({ "Export": "DISABLED" }), false),
        (
            "the transparency logging preference, disabled",
            json!({ "CertificateTransparencyLoggingPreference": "DISABLED" }),
            false,
        ),
        (
            "the transparency logging preference, enabled",
            json!({ "CertificateTransparencyLoggingPreference": "ENABLED" }),
            false,
        ),
        (
            "both public-only members at once",
            json!({
                "Export": "ENABLED",
                "CertificateTransparencyLoggingPreference": "ENABLED",
            }),
            false,
        ),
        (
            "a public-only member beside the validation method",
            json!({ "Export": "ENABLED", "ValidationMethod": "DNS" }),
            false,
        ),
        (
            "the validation method alone",
            json!({ "ValidationMethod": "DNS" }),
            true,
        ),
        ("an empty options structure", json!({}), true),
    ];

    for (index, (case, options, supported)) in cases.iter().enumerate() {
        let domain_name = format!("options-{index}.private.example.com");
        let (status, response) = emulator
            .acm(
                "RequestCertificate",
                &json!({
                    "DomainName": &domain_name,
                    "CertificateAuthorityArn": &ca_arn,
                    "Options": options,
                }),
            )
            .await;

        if !*supported {
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException, got {status} {response}"
            );
            assert_eq!(
                error_message(&response),
                REFUSAL,
                "case {case:?}: expected the unsupported-options sentence, got {response}"
            );
            assert!(
                !listed_domains(&emulator).await.contains(&domain_name),
                "case {case:?}: a refused request must create nothing, yet {domain_name} is \
                 listed"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: a private request may carry this payload, got {status} {response}"
        );
        let arn = Emulator::member(case, &response, "CertificateArn");
        make_validation_due_now(&emulator.engine);
        let detail = describe(&emulator.router, &arn).await;
        assert_eq!(
            (detail["Status"].as_str(), detail["Type"].as_str()),
            (Some("ISSUED"), Some("PRIVATE")),
            "case {case:?}: the control request reaches an issued private certificate, got \
             {detail}"
        );
        assert!(
            listed_domains(&emulator).await.contains(&domain_name),
            "case {case:?}: the certificate the request created must be listed"
        );
    }

    // The same request WITHOUT an `Options` member at all is served too, so what the rows
    // above were refused for is the payload and not the private authority.
    let arn = emulator
        .request_certificate(
            "no options at all",
            &json!({
                "DomainName": "options-none.private.example.com",
                "CertificateAuthorityArn": &ca_arn,
            }),
        )
        .await;
    make_validation_due_now(&emulator.engine);
    let detail = describe(&emulator.router, &arn).await;
    assert_eq!(
        (detail["Status"].as_str(), detail["Type"].as_str()),
        (Some("ISSUED"), Some("PRIVATE")),
        "case no options at all: expected an issued private certificate, got {detail}"
    );
}

/// `ExportCertificate` on `router` for `arn` under `passphrase`, as `(status, body)` — the
/// call a suite makes when the certificate is beside the point, because the request walk
/// answers before any store is read.
async fn export_on(
    router: &smithy_server_runtime::MultiServiceRouter,
    arn: &str,
    passphrase: &[u8],
) -> (u16, Value) {
    crate::certificate_lifecycle::call(
        router,
        "ExportCertificate",
        &json!({
            "CertificateArn": arn,
            "Passphrase": aws_smithy_types::base64::encode(passphrase),
        }),
    )
    .await
}

/// Every `DomainName` `ListCertificates` reports, so a refused request can be shown to have
/// created nothing.
async fn listed_domains(emulator: &Emulator) -> Vec<String> {
    let (status, response) = emulator.acm("ListCertificates", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListCertificates must succeed, got {status} {response}"
    );
    response["CertificateSummaryList"]
        .as_array()
        .unwrap_or_else(|| panic!("no CertificateSummaryList in {response}"))
        .iter()
        .filter_map(|summary| summary["DomainName"].as_str().map(str::to_string))
        .collect()
}
