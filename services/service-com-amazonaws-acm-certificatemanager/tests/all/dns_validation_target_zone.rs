// SPDX-License-Identifier: CC0-1.0

//! WHICH ZONE a domain-validation challenge target is published in, end to end over the
//! wire (`POST /`, `X-Amz-Target: CertificateManager.<Op>`, awsJson1_1).
//!
//! RULE under test: the challenge target this service hands a caller is a name in the
//! VALIDATION ZONE its own challenge surface answers from — fixed text — and the labels
//! ahead of that zone are the per-validation values. `ResourceRecord$Value` is "the value
//! of the CNAME record to add to your DNS database. This is supplied by ACM", so the
//! target is not an address the caller dials: it is the right-hand side of a record the
//! caller PUBLISHES in its own DNS, which the issuing service then resolves from the
//! public root down. The zone therefore belongs to that surface and is the same for every
//! caller, so no part of it is read off the endpoint a request reached this emulator on.
//!
//! The rows span what the rule generalises over: the authority the minting request
//! addressed (a loopback literal with and without a port, a loopback NAME, a bracketed
//! IPv6 literal, one of AWS's own endpoint hosts, an operator's own name for this
//! emulator, and no host at all), the form of the name being validated (apex, deep
//! subdomain, wildcard), every surface that mints a challenge target (a certificate
//! request, a migration of a certificate onto DNS, an ACME domain validation's
//! prevalidation record) and both challenge methods whose evidence names a host (the DNS
//! CNAME target and the HTTP redirect target).
//!
//! Every target is read back through a DIFFERENT operation than the one that minted it,
//! and the sub-member assertions are the per-validation labels' SHAPE only: one run's
//! token is a value, not a requirement.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::acme_domain_validation_lifecycle::{describe_validation, endpoint_body};
use crate::acme_endpoint_url_reaches_the_caller::call_at;
use crate::certificate_domain_validations::PRIVATE_CA_ARN;
use crate::certificate_lifecycle::{
    call, describe, hold_pending_validations, request_certificate, router_with_engine,
    validation_zone, REGION,
};
use crate::certificate_validation_state_machine::make_validation_due_now;
use crate::published_validation_target_and_instants::described_targets;

/// The zone ACM's own `ResourceRecord$Value` doc writes a validation target in
/// (`_3639ac533e.acm-validations.aws.`): the fixed text of every target, named here so the
/// service's own constant is asserted against the documented value rather than against
/// itself.
const DOCUMENTED_VALIDATION_ZONE: &str = "acm-validations.aws";

/// The number of characters in the challenge token label of a target, as the same doc
/// shows one: 32 lower-case hex digits behind the leading `_`.
const TOKEN_LENGTH: usize = 32;

/// One row of the addressing table: what the caller reached, and the `Host` it addressed
/// (`None` for a caller that names no host at all, which is what an in-process caller
/// sends).
const ADDRESSES: &[(&str, Option<&str>)] = &[
    ("the loopback address and the data port", Some("127.0.0.1:9297")),
    ("the loopback address with no port", Some("127.0.0.1")),
    ("a loopback name", Some("localhost:9297")),
    ("a bracketed IPv6 loopback literal", Some("[::1]:9297")),
    ("one of AWS's own endpoint hosts", Some("acm.us-west-2.amazonaws.com")),
    ("an operator's own name for this emulator", Some("emulator.internal.example:8443")),
    ("a caller that names no host at all", None),
];

/// The forms of a validated name one row covers: an apex, a deep subdomain and a wildcard,
/// each under a zone of its own so every one of them is proved by a target of its own.
const NAME_FORMS: &[&str] = &["{row}.example.com", "a.b.{row}.example.net", "*.{row}.example.org"];

/// Assert `value` is a challenge target in the validation zone, and return the zone it
/// carries, so a caller can check every row published the SAME zone.
///
/// The two labels ahead of the zone are per-validation values: only their shape is
/// asserted — a leading `_<32 hex>` token, then a short lower-case alphanumeric label —
/// never one run's text.
fn assert_target_in_validation_zone(case: &str, value: &str) -> String {
    let zone = validation_zone();
    let body = value.strip_suffix('.').unwrap_or_else(|| {
        panic!("case {case}: a CNAME target is a fully qualified name, got {value:?}")
    });
    let labels: Vec<&str> = body.split('.').collect();
    assert!(
        labels.len() > 2,
        "case {case}: expected a token and a per-validation label ahead of {zone}, \
         got {value:?}"
    );
    let token = labels[0];
    let label = labels[1];
    let carried = labels[2..].join(".");
    assert_eq!(
        carried, zone,
        "case {case}: expected a target in {zone}, got {value:?}"
    );
    let digits = token.strip_prefix('_').unwrap_or_else(|| {
        panic!("case {case}: expected a _-prefixed challenge token, got {value:?}")
    });
    assert!(
        digits.len() == TOKEN_LENGTH && digits.chars().all(|digit| digit.is_ascii_hexdigit()),
        "case {case}: expected a {TOKEN_LENGTH}-character hex challenge token, got {value:?}"
    );
    assert!(
        !label.is_empty()
            && label
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()),
        "case {case}: expected a per-validation label under {zone}, got {value:?}"
    );
    carried
}

/// The names one row covers, each carrying the row's index so no two rows share a name.
fn row_names(row: usize) -> Vec<String> {
    NAME_FORMS
        .iter()
        .map(|form| form.replace("{row}", &format!("zone-row-{row}")))
        .collect()
}

/// RULE: the service's own validation zone is the documented fixed text, which is what
/// every assertion below compares a published target against.
#[tokio::test]
async fn the_validation_zone_is_the_documented_fixed_text() {
    assert_eq!(
        validation_zone(),
        DOCUMENTED_VALIDATION_ZONE,
        "the validation zone is the one the ResourceRecord$Value doc writes out, \
         got {:?}",
        validation_zone()
    );
}

/// RULE: a certificate's DNS challenge targets are published in the validation zone
/// whatever authority the request that minted them addressed.
#[tokio::test]
async fn a_requested_certificate_publishes_its_target_in_the_validation_zone() {
    let mut zones: BTreeSet<String> = BTreeSet::new();
    for (row, (case, host)) in ADDRESSES.iter().enumerate() {
        // A fresh store per row, so one row's certificate cannot explain another's.
        let (router, engine) = router_with_engine();
        let names = row_names(row);
        let (status, response) = call_at(
            &router,
            *host,
            REGION,
            "RequestCertificate",
            &json!({
                "DomainName": names[0],
                "SubjectAlternativeNames": names[1..],
                "ValidationMethod": "DNS",
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: RequestCertificate must succeed, got {status} {response}"
        );
        let arn = response["CertificateArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no CertificateArn in {response}"))
            .to_string();
        // Hold the owed validation outcome so the evidence under test stays live for the
        // whole row, exactly as the sibling suites of this crate do.
        hold_pending_validations(&engine);

        let targets = described_targets(&router, case, &arn).await;
        assert_eq!(
            targets.len(),
            names.len(),
            "case {case}: expected one validation per covered name, got {targets:?}"
        );
        for (domain, value) in &targets {
            zones.insert(assert_target_in_validation_zone(
                &format!("{case}/{domain}"),
                value,
            ));
        }
        // A read reports what was minted: the second read answers the first one's values.
        assert_eq!(
            described_targets(&router, case, &arn).await,
            targets,
            "case {case}: repeated reads must report the same validation targets"
        );
    }
    assert_eq!(
        zones.len(),
        1,
        "every caller is handed the same validation zone, got {zones:?}"
    );
}

/// RULE, on the other certificate surface that mints a challenge: a certificate MIGRATED
/// onto DNS by `UpdateCertificateOptions` publishes its re-minted target in the same zone,
/// whatever authority the migrating request addressed.
#[tokio::test]
async fn a_migration_onto_dns_publishes_its_target_in_the_validation_zone() {
    let mut zones: BTreeSet<String> = BTreeSet::new();
    for (row, (case, host)) in ADDRESSES.iter().enumerate() {
        let (router, engine) = router_with_engine();
        let names = row_names(row);
        // Reconfiguring a certificate's options is for one ACM has issued, which a
        // private-CA request becomes once the outcome it is owed falls due.
        let arn = request_certificate(
            &router,
            &json!({
                "DomainName": names[0],
                "SubjectAlternativeNames": names[1..],
                "ValidationMethod": "EMAIL",
                "CertificateAuthorityArn": PRIVATE_CA_ARN,
            }),
        )
        .await;
        make_validation_due_now(&engine);
        let (status, response) = call_at(
            &router,
            *host,
            REGION,
            "UpdateCertificateOptions",
            &json!({
                "CertificateArn": arn,
                "Options": { "ValidationMethod": "DNS" },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: migrating onto DNS must succeed, got {status} {response}"
        );

        let targets = described_targets(&router, case, &arn).await;
        assert_eq!(
            targets.len(),
            names.len(),
            "case {case}: expected one validation per covered name, got {targets:?}"
        );
        for (domain, value) in &targets {
            zones.insert(assert_target_in_validation_zone(
                &format!("{case}/{domain}"),
                value,
            ));
        }
    }
    assert_eq!(
        zones.len(),
        1,
        "every caller is handed the same validation zone, got {zones:?}"
    );
}

/// RULE, on the other method whose evidence names a host: the URL an HTTP-validated name's
/// redirect points at is on a host in the validation zone, whatever authority the request
/// addressed — the token is fetched from the CALLER's own name, and the content it has to
/// answer with lives on the challenge surface.
#[tokio::test]
async fn an_http_validation_redirects_to_the_validation_zone() {
    let zone = validation_zone();
    for (row, (case, host)) in ADDRESSES.iter().enumerate() {
        let (router, engine) = router_with_engine();
        let names = row_names(row);
        let (status, response) = call_at(
            &router,
            *host,
            REGION,
            "RequestCertificate",
            &json!({
                "DomainName": names[0],
                "SubjectAlternativeNames": names[1..],
                "ValidationMethod": "HTTP",
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: RequestCertificate must succeed, got {status} {response}"
        );
        let arn = response["CertificateArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no CertificateArn in {response}"))
            .to_string();
        hold_pending_validations(&engine);

        let detail = describe(&router, &arn).await;
        let validations = detail["DomainValidationOptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            validations.len(),
            names.len(),
            "case {case}: expected one validation per covered name, got {detail}"
        );
        for validation in &validations {
            let domain = validation["DomainName"].as_str().unwrap_or_default();
            let to = validation["HttpRedirect"]["RedirectTo"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}/{domain}: no RedirectTo in {validation}"));
            let authority = to
                .strip_prefix("http://")
                .and_then(|rest| rest.split('/').next())
                .unwrap_or_default();
            assert!(
                authority.ends_with(&format!(".{zone}")),
                "case {case}/{domain}: expected the redirect target on a host in {zone}, \
                 got {to:?}"
            );
        }
    }
}

/// RULE, on the third surface that mints one: an ACME domain validation's prevalidation
/// record points at a target in the same zone, whatever authority created it.
#[tokio::test]
async fn an_acme_prevalidation_publishes_its_target_in_the_validation_zone() {
    let mut zones: BTreeSet<String> = BTreeSet::new();
    for (row, (case, host)) in ADDRESSES.iter().enumerate() {
        let (router, _engine) = router_with_engine();
        let (status, response) =
            call_at(&router, *host, REGION, "CreateAcmeEndpoint", &endpoint_body()).await;
        assert_eq!(
            status, 200,
            "case {case}: CreateAcmeEndpoint must succeed, got {status} {response}"
        );
        let endpoint = response["AcmeEndpointArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no AcmeEndpointArn in {response}"))
            .to_string();

        let domain = format!("acme-zone-row-{row}.example.com");
        let (status, response) = call_at(
            &router,
            *host,
            REGION,
            "CreateAcmeDomainValidation",
            &json!({
                "AcmeEndpointArn": endpoint,
                "DomainName": domain,
                "PrevalidationOptions": { "DnsPrevalidation": {} },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: CreateAcmeDomainValidation must succeed, got {status} {response}"
        );
        let arn = response["AcmeDomainValidationArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no AcmeDomainValidationArn in {response}"))
            .to_string();

        let validation = describe_validation(&router, case, &arn).await;
        let value = validation["PrevalidationDetails"]["DnsPrevalidation"]["ResourceRecord"]
            ["Value"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no prevalidation target in {validation}"));
        zones.insert(assert_target_in_validation_zone(case, value));
    }
    assert_eq!(
        zones.len(),
        1,
        "every caller is handed the same validation zone, got {zones:?}"
    );
}

/// RULE, read through the operation a client polls for the record to publish: the challenge
/// a validation configuration carries names the same target in the same zone as the
/// certificate's own detail.
#[tokio::test]
async fn a_listed_challenge_carries_the_same_target_as_the_detail() {
    let (router, engine) = router_with_engine();
    let names = row_names(ADDRESSES.len());
    let arn = request_certificate(
        &router,
        &json!({
            "DomainName": names[0],
            "SubjectAlternativeNames": names[1..],
            "ValidationMethod": "DNS",
        }),
    )
    .await;
    // The challenge lands on the validation configuration a span after the request minted
    // it; move that stored instant into the past rather than waiting it out.
    crate::certificate_lifecycle::publish_validation_challenges_now(&engine);

    let (status, listed) = call(
        &router,
        "ListCertificateDomainValidations",
        &json!({ "CertificateArn": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListCertificateDomainValidations must succeed, got {status} {listed}"
    );
    let detail = described_targets(&router, "the listed challenge", &arn).await;
    let summaries = listed["DomainValidationSummaryList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        summaries.len(),
        detail.len(),
        "every covered name is summarised, got {listed}"
    );
    for summary in &summaries {
        let domain = summary["DomainName"].as_str().unwrap_or_default().to_string();
        let value = challenge_target(&domain, summary);
        let described = detail
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&domain))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| panic!("case {domain}: no described validation in {detail:?}"));
        assert_eq!(
            value, described,
            "case {domain}: the listed challenge carries the target the detail reports"
        );
        assert_target_in_validation_zone(&domain, &value);
    }
}

/// The CNAME target one summary's DNS challenge carries.
fn challenge_target(domain: &str, summary: &Value) -> String {
    summary["RequestedValidationConfiguration"]["ValidationChallenge"]["DnsValidationChallenge"]
        ["ResourceRecord"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {domain}: no challenge target in {summary}"))
        .to_string()
}
