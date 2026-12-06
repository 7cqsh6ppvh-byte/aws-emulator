// SPDX-License-Identifier: CC0-1.0

//! The ONE certificate a private CA signs before it holds a certificate of its own.
//!
//! The rule under test: a private CA signs with its own key, so it issues only while it is
//! `ACTIVE` — except for the certificate that MAKES it active, a root CA's self-signed
//! certificate. That is the documented procedure for creating a root CA (create the CA,
//! read its certification request, issue it under the root CA certificate template, import
//! what comes back), so `IssueCertificate` is answered for a CA still waiting for its
//! certificate when, and only when, all four hold: the CA is a `ROOT`, it is in
//! `PENDING_CERTIFICATE`, the request names the root CA certificate template, and the
//! certification request presented is the CA's OWN. Anything else asked of a CA outside
//! `ACTIVE` is `InvalidStateException`.
//!
//! The rows differ along each of those four conditions in turn, and the control rows are
//! the issuances a CA in `ACTIVE` answers. WHICH template names the root CA certificate is
//! read off the KIND portion of the template's name, so every variant of that kind names it;
//! the second table below spans those variants. Every call goes over the wire through the
//! harness in [`super::private_ca_lifecycle`].

use serde_json::{json, Value};
use service_com_amazonaws_acmpca_acmprivateca::state::ISSUANCE_INVALID_STATE_MESSAGE;
use x509_cert::der::Decode;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::SubjectAltName;
use x509_cert::Certificate;

use crate::private_ca_lifecycle::{
    blob, certificate_of, poll_until, root_ca_request, string, subject_common_name, Emulator,
};
use crate::resource_policy::error_message;

/// The template that produces a ROOT CA's own certificate.
const ROOT_CA_TEMPLATE: &str = "arn:aws:acm-pca:::template/RootCACertificate/V1";

/// The template that produces an end-entity (leaf) certificate, which is what a CA issues
/// once it is active.
const END_ENTITY_TEMPLATE: &str = "arn:aws:acm-pca:::template/EndEntityCertificate/V1";

/// The same root CA certificate as [`ROOT_CA_TEMPLATE`], taking the rest of its content from
/// the API.
const ROOT_CA_PASSTHROUGH_TEMPLATE: &str =
    "arn:aws:acm-pca:::template/RootCACertificate_APIPassthrough/V1";

/// The same root CA certificate, taking its content from the API and from the certification
/// request.
const ROOT_CA_CSR_PASSTHROUGH_TEMPLATE: &str =
    "arn:aws:acm-pca:::template/RootCACertificate_APICSRPassthrough/V1";

/// The `subjectAltName` extension, RFC 5280 section 4.2.1.6.
const SUBJECT_ALT_NAME_OID: &str = "2.5.29.17";

/// The alternative name the `ApiPassthrough` of the activation test supplies. A CA's own
/// certification request asks for none, so a certificate carrying it took the API's.
const API_ALTERNATIVE_NAME: &str = "api-root.pca.example.test";

/// The status a CA waiting for its own certificate reports
/// (`CertificateAuthority$Status`).
const PENDING_CERTIFICATE: &str = "PENDING_CERTIFICATE";

/// A CA of `kind` with `common_name` as its subject, waited past the transition its
/// creation owes so its certification request is available, and that request.
async fn pending_ca(emulator: &Emulator, case: &str, common_name: &str, kind: &str) -> (String, String) {
    let mut body = root_ca_request(common_name);
    body["CertificateAuthorityType"] = json!(kind);
    let created = emulator
        .ok(case, "CreateCertificateAuthority", &body)
        .await;
    let arn = string(&created, "CertificateAuthorityArn", case);
    // Creation settles on the clock, so the suite looks again until the CA is waiting for its
    // certificate rather than waiting a span of its own.
    poll_until(
        emulator,
        case,
        "DescribeCertificateAuthority",
        &json!({"CertificateAuthorityArn": arn}),
        |status, answer| {
            status == 200
                && answer["CertificateAuthority"]["Status"].as_str() == Some(PENDING_CERTIFICATE)
        },
    )
    .await;
    let reported = emulator
        .ok(
            case,
            "GetCertificateAuthorityCsr",
            &json!({"CertificateAuthorityArn": arn}),
        )
        .await;
    let csr = string(&reported, "Csr", case);
    (arn, csr)
}

/// An `IssueCertificate` request body for `ca_arn` over `csr`, under `template`.
fn issuance(ca_arn: &str, csr: &str, template: Option<&str>) -> Value {
    let mut body = json!({
        "CertificateAuthorityArn": ca_arn,
        "Csr": blob(csr),
        "SigningAlgorithm": "SHA256WITHRSA",
        "Validity": {"Type": "DAYS", "Value": 3650},
    });
    if let Some(template) = template {
        body["TemplateArn"] = json!(template);
    }
    body
}

/// A CA waiting for its certificate signs its OWN certification request under the root CA
/// certificate template, and nothing else: each condition the exception rests on, dropped
/// in turn, is the state refusal.
#[tokio::test]
async fn only_a_root_cas_own_request_is_signed_before_it_holds_a_certificate() {
    let emulator = Emulator::new();

    let (root, root_csr) = pending_ca(&emulator, "a pending root CA", "root-self", "ROOT").await;
    let (subordinate, subordinate_csr) = pending_ca(
        &emulator,
        "a pending subordinate CA",
        "sub-self",
        "SUBORDINATE",
    )
    .await;

    // Each row drops exactly one of the four conditions the exception rests on.
    let rows: Vec<(&str, Value)> = vec![
        (
            "the root CA's own request under the end-entity template",
            issuance(&root, &root_csr, Some(END_ENTITY_TEMPLATE)),
        ),
        (
            "the root CA's own request under no template at all",
            issuance(&root, &root_csr, None),
        ),
        (
            "another CA's request under the root CA template",
            issuance(&root, &subordinate_csr, Some(ROOT_CA_TEMPLATE)),
        ),
        (
            "a subordinate CA signing its own request under the root CA template",
            issuance(&subordinate, &subordinate_csr, Some(ROOT_CA_TEMPLATE)),
        ),
    ];

    for (case, body) in &rows {
        let refused = emulator
            .refused(case, "IssueCertificate", body, "InvalidStateException")
            .await;
        let message = error_message(&refused, case);
        assert_eq!(
            message, ISSUANCE_INVALID_STATE_MESSAGE,
            "case {case:?}: expected the service's issuance state sentence, got {message:?}"
        );
    }

    // And the one request that satisfies all four is signed — which is what makes the CA
    // active: the certificate it answers with is the one the import then holds.
    let case = "the root CA's own request under the root CA template";
    let issued = emulator
        .ok(
            case,
            "IssueCertificate",
            &issuance(&root, &root_csr, Some(ROOT_CA_TEMPLATE)),
        )
        .await;
    let certificate_arn = string(&issued, "CertificateArn", case);
    assert!(
        certificate_arn.starts_with(&format!("{root}/certificate/")),
        "case {case:?}: expected a certificate ARN of {root:?}, got {certificate_arn:?}"
    );
    // Issuance completes on the clock, so the suite looks again until the certificate is
    // served rather than waiting a span of its own.
    let certificate = served_certificate(&emulator, case, &root, &certificate_arn).await;
    assert!(
        certificate.contains("-----BEGIN CERTIFICATE-----"),
        "case {case:?}: expected a PEM-framed certificate, got {certificate:?}"
    );

    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &json!({
                "CertificateAuthorityArn": root,
                "Certificate": blob(&certificate),
            }),
        )
        .await;
    let described = emulator
        .ok(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": root}),
        )
        .await;
    let status = string(
        described
            .get("CertificateAuthority")
            .unwrap_or(&Value::Null),
        "Status",
        case,
    );
    assert_eq!(
        status, "ACTIVE",
        "case {case:?}: expected the imported certificate to activate the CA, got {status:?}"
    );

    // The control: an ACTIVE CA signs a request that is not its own, under the template a
    // leaf is issued with — the issuance the exception above is NOT about. Its validity is
    // shorter than the root certificate's, because a leaf may not outlive its issuer
    // (`IssueCertificateRequest$Validity`).
    let case = "an active CA signing another request";
    let mut leaf_request = issuance(&root, &subordinate_csr, Some(END_ENTITY_TEMPLATE));
    leaf_request["Validity"] = json!({"Type": "DAYS", "Value": 30});
    let leaf = emulator.ok(case, "IssueCertificate", &leaf_request).await;
    let leaf_arn = string(&leaf, "CertificateArn", case);
    assert!(
        leaf_arn.starts_with(&format!("{root}/certificate/")),
        "case {case:?}: expected a certificate ARN of {root:?}, got {leaf_arn:?}"
    );

    // And the CA that was never activated still signs nothing, however long it waits: its
    // own request under the root template is the one row it could ever answer, and it is a
    // subordinate.
    let case = "the subordinate CA after the root was activated";
    let refused = emulator
        .refused(
            case,
            "IssueCertificate",
            &issuance(&subordinate, &root_csr, Some(END_ENTITY_TEMPLATE)),
            "InvalidStateException",
        )
        .await;
    let message = error_message(&refused, case);
    assert_eq!(
        message, ISSUANCE_INVALID_STATE_MESSAGE,
        "case {case:?}: expected the service's issuance state sentence, got {message:?}"
    );
}

/// The PEM `GetCertificate` serves for `certificate_arn`.
///
/// Issuance completes on the clock, so the suite looks again until the certificate is served
/// rather than waiting a span of its own.
async fn served_certificate(
    emulator: &Emulator,
    case: &str,
    ca_arn: &str,
    certificate_arn: &str,
) -> String {
    let served = poll_until(
        emulator,
        case,
        "GetCertificate",
        &json!({"CertificateAuthorityArn": ca_arn, "CertificateArn": certificate_arn}),
        |status, _| status == 200,
    )
    .await;
    string(&served, "Certificate", case)
}

/// The DNS names `certificate` carries in its `subjectAltName` extension (RFC 5280 section
/// 4.2.1.6); none for a certificate carrying no such extension.
fn dns_names(certificate: &Certificate, case: &str) -> Vec<String> {
    let Some(carried) = certificate
        .tbs_certificate
        .extensions
        .iter()
        .flatten()
        .find(|extension| extension.extn_id.to_string() == SUBJECT_ALT_NAME_OID)
    else {
        return Vec::new();
    };
    SubjectAltName::from_der(carried.extn_value.as_bytes())
        .unwrap_or_else(|error| panic!("case {case:?}: expected a DER subjectAltName: {error}"))
        .0
        .iter()
        .filter_map(|name| match name {
            GeneralName::DnsName(dns) => Some(dns.to_string()),
            _ => None,
        })
        .collect()
}

/// The template ARNs of the tables below, from the catalog
/// `IssueCertificateRequest$TemplateArn` publishes ("For a list of TemplateArn values
/// supported by Amazon Web Services Private CA, see Understanding Certificate Templates"):
/// a name is the KIND of certificate it defines, with the `Blank…` prefix, the `PathLenN`
/// depth, the `CriticalBasicConstraints` portion and the `_APIPassthrough` /
/// `_APICSRPassthrough` suffix its variants carry, and a version of the template's own.
const TEMPLATE_PREFIX: &str = "arn:aws:acm-pca:::template/";

/// Which template names the ROOT CA certificate is decided by the KIND portion of its name,
/// so every variant of that kind is answered for a root CA signing its own certification
/// request: the `Blank…` ones and the passthrough ones alike, whatever version the ARN names.
/// A template of any OTHER kind — a subordinate CA's certificate, an end-entity one, a kind
/// this service does not publish — is not the certificate such a CA can sign, so it is the
/// state refusal.
#[tokio::test]
async fn every_variant_of_the_root_ca_certificate_kind_signs_a_pending_roots_own_request() {
    let emulator = Emulator::new();
    let common_name = "root-template-variants";
    let (root, root_csr) = pending_ca(&emulator, "a pending root CA", common_name, "ROOT").await;

    // (case, the template name the request carries, whether a pending ROOT CA signs its own
    // request under it). The rows differ along each portion a variant of one kind may carry
    // — the blank prefix, the published depth, the critical-basic-constraints portion, each
    // passthrough suffix and the version — and along the KIND itself, which is the one
    // portion that decides.
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "the bare root CA kind",
            format!("{TEMPLATE_PREFIX}RootCACertificate/V1"),
            true,
        ),
        (
            "the root CA kind at a later version of its own",
            format!("{TEMPLATE_PREFIX}RootCACertificate/V2"),
            true,
        ),
        (
            "the root CA kind passing the API through",
            format!("{TEMPLATE_PREFIX}RootCACertificate_APIPassthrough/V1"),
            true,
        ),
        (
            "the root CA kind passing the API and the CSR through",
            format!("{TEMPLATE_PREFIX}RootCACertificate_APICSRPassthrough/V1"),
            true,
        ),
        (
            "a blank root CA kind of depth zero",
            format!("{TEMPLATE_PREFIX}BlankRootCACertificate_PathLen0_APIPassthrough/V1"),
            true,
        ),
        (
            "a blank root CA kind of depth three passing the CSR through",
            format!("{TEMPLATE_PREFIX}BlankRootCACertificate_PathLen3_APICSRPassthrough/V1"),
            true,
        ),
        (
            "a blank root CA kind that defines critical basic constraints",
            format!(
                "{TEMPLATE_PREFIX}BlankRootCACertificate_PathLen2_\
                 CriticalBasicConstraints_APIPassthrough/V1"
            ),
            true,
        ),
        // Another KIND of certificate, however the variant is spelled: not the certificate a
        // CA waiting for its own can sign.
        (
            "a subordinate CA kind of depth zero",
            format!("{TEMPLATE_PREFIX}SubordinateCACertificate_PathLen0/V1"),
            false,
        ),
        (
            "a subordinate CA kind passing the API through",
            format!("{TEMPLATE_PREFIX}SubordinateCACertificate_PathLen2_APIPassthrough/V1"),
            false,
        ),
        (
            "a blank subordinate CA kind",
            format!(
                "{TEMPLATE_PREFIX}BlankSubordinateCACertificate_PathLen0_\
                 CriticalBasicConstraints_APIPassthrough/V1"
            ),
            false,
        ),
        (
            "an end-entity kind passing the API through",
            format!("{TEMPLATE_PREFIX}EndEntityCertificate_APIPassthrough/V1"),
            false,
        ),
        (
            "a code-signing kind",
            format!("{TEMPLATE_PREFIX}CodeSigningCertificate/V1"),
            false,
        ),
        (
            "a kind outside the published ones",
            format!("{TEMPLATE_PREFIX}NoSuchCertificateKind_APIPassthrough/V1"),
            false,
        ),
    ];

    let mut issued: Vec<(&str, String)> = Vec::new();
    for (case, template, answered) in &rows {
        let body = issuance(&root, &root_csr, Some(template));
        if *answered {
            let answer = emulator.ok(case, "IssueCertificate", &body).await;
            let certificate_arn = string(&answer, "CertificateArn", case);
            assert!(
                certificate_arn.starts_with(&format!("{root}/certificate/")),
                "case {case:?}: expected a certificate ARN of {root:?}, got {certificate_arn:?}"
            );
            issued.push((case, certificate_arn));
        } else {
            let refused = emulator
                .refused(case, "IssueCertificate", &body, "InvalidStateException")
                .await;
            let message = error_message(&refused, case);
            assert_eq!(
                message, ISSUANCE_INVALID_STATE_MESSAGE,
                "case {case:?}: expected the service's issuance state sentence, got {message:?}"
            );
        }
    }

    // Every certificate those rows answered is the CA's OWN self-signed one: the subject it
    // certifies and the issuer that signed it are both this CA.
    for (case, certificate_arn) in &issued {
        let certificate = served_certificate(&emulator, case, &root, certificate_arn).await;
        let parsed = certificate_of(&certificate, case);
        let subject = subject_common_name(&parsed.tbs_certificate.subject);
        let issuer = subject_common_name(&parsed.tbs_certificate.issuer);
        assert_eq!(
            subject, common_name,
            "case {case:?}: expected the CA's own subject, got {subject:?}"
        );
        assert_eq!(
            issuer, common_name,
            "case {case:?}: expected a self-signed certificate, got the issuer {issuer:?}"
        );
    }

    // The kind decides which certificate was asked for; it does not loosen the other three
    // conditions. A request a root CA does not own, and a SUBORDINATE CA's own request, are
    // the state refusal under the very variants the rows above answered.
    let (subordinate, subordinate_csr) = pending_ca(
        &emulator,
        "a pending subordinate CA",
        "sub-template-variants",
        "SUBORDINATE",
    )
    .await;
    let elsewhere: Vec<(&str, Value)> = vec![
        (
            "another CA's request under a root CA passthrough template",
            issuance(&root, &subordinate_csr, Some(ROOT_CA_PASSTHROUGH_TEMPLATE)),
        ),
        (
            "a subordinate CA's own request under a root CA passthrough template",
            issuance(
                &subordinate,
                &subordinate_csr,
                Some(ROOT_CA_CSR_PASSTHROUGH_TEMPLATE),
            ),
        ),
    ];
    for (case, body) in &elsewhere {
        let refused = emulator
            .refused(case, "IssueCertificate", body, "InvalidStateException")
            .await;
        let message = error_message(&refused, case);
        assert_eq!(
            message, ISSUANCE_INVALID_STATE_MESSAGE,
            "case {case:?}: expected the service's issuance state sentence, got {message:?}"
        );
    }
}

/// A root CA whose own certificate is meant to carry API-supplied content is activated with
/// it: the passthrough variants of the root CA certificate kind are answered for the CA's own
/// request, the `ApiPassthrough` they carry reaches the certificate — "An APIPassthrough or
/// APICSRPassthrough template variant must be selected, or else this parameter is ignored"
/// (`IssueCertificateRequest$ApiPassthrough`) — and importing that certificate makes the CA
/// `ACTIVE`.
#[tokio::test]
async fn a_root_ca_is_activated_by_its_own_certificate_carrying_api_supplied_content() {
    let emulator = Emulator::new();
    let (root, root_csr) =
        pending_ca(&emulator, "a pending root CA", "root-api-content", "ROOT").await;

    // The `ApiPassthrough` every row carries: one alternative name, supplied by the API.
    let passthrough = json!({
        "Extensions": {"SubjectAlternativeNames": [{"DnsName": API_ALTERNATIVE_NAME}]},
    });

    // (case, the root CA template named, whether that variant applies the ApiPassthrough)
    let rows: Vec<(&str, &str, bool)> = vec![
        (
            "the root CA kind passing the API through",
            ROOT_CA_PASSTHROUGH_TEMPLATE,
            true,
        ),
        (
            "the root CA kind passing the API and the CSR through",
            ROOT_CA_CSR_PASSTHROUGH_TEMPLATE,
            true,
        ),
        (
            "the bare root CA kind, which ignores an ApiPassthrough",
            ROOT_CA_TEMPLATE,
            false,
        ),
    ];

    let mut issued: Vec<(&str, bool, String)> = Vec::new();
    for (case, template, applies) in &rows {
        let mut body = issuance(&root, &root_csr, Some(template));
        body["ApiPassthrough"] = passthrough.clone();
        let answer = emulator.ok(case, "IssueCertificate", &body).await;
        let certificate_arn = string(&answer, "CertificateArn", case);
        issued.push((case, *applies, certificate_arn));
    }

    let mut activating: Option<String> = None;
    for (case, applies, certificate_arn) in &issued {
        let certificate = served_certificate(&emulator, case, &root, certificate_arn).await;
        let parsed = certificate_of(&certificate, case);
        let names = dns_names(&parsed, case);
        if *applies {
            assert_eq!(
                names,
                vec![API_ALTERNATIVE_NAME.to_string()],
                "case {case:?}: expected the API-supplied alternative name, got {names:?}"
            );
            activating = activating.or(Some(certificate));
        } else {
            assert!(
                names.is_empty(),
                "case {case:?}: a template that ignores the ApiPassthrough carries none of \
                 its names, got {names:?}"
            );
        }
    }

    // And that certificate is what activates the CA, which is the whole point of the
    // issuance: the CA holds the certificate it signed for itself.
    let case = "the activation under a passthrough template";
    let certificate = activating.unwrap_or_else(|| {
        panic!("case {case:?}: expected a passthrough row to have answered a certificate")
    });
    emulator
        .ok(
            case,
            "ImportCertificateAuthorityCertificate",
            &json!({
                "CertificateAuthorityArn": root,
                "Certificate": blob(&certificate),
            }),
        )
        .await;
    let described = emulator
        .ok(
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": root}),
        )
        .await;
    let status = string(&described["CertificateAuthority"], "Status", case);
    assert_eq!(
        status, "ACTIVE",
        "case {case:?}: expected the imported certificate to activate the CA, got {status:?}"
    );
    let served = emulator
        .ok(
            case,
            "GetCertificateAuthorityCertificate",
            &json!({"CertificateAuthorityArn": root}),
        )
        .await;
    let held = string(&served, "Certificate", case);
    let names = dns_names(&certificate_of(&held, case), case);
    assert_eq!(
        names,
        vec![API_ALTERNATIVE_NAME.to_string()],
        "case {case:?}: expected the activated CA to hold the certificate carrying the \
         API-supplied name, got {names:?}"
    );
}
