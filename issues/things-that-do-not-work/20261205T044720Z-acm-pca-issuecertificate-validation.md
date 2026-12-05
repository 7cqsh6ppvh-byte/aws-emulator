Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 86769d610bef8860bce09ff59ebac77a3cc039d2

# IssueCertificate issues certificates from a SERVICE_AFFILIATED CA, which only its affiliated service may issue from

_Filed: 2026-12-05T04:47:20Z_
_Operation: IssueCertificate | Class: validation_

> _Note: this issue was identified against the code base at commit `86769d610bef8860bce09ff59ebac77a3cc039d2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CertificateAuthorityUsageMode$SERVICE_AFFILIATED` states that only the affiliated AWS service can issue certificates from such a CA. The IssueCertificate handler reads `record.usage_mode` only to apply the SHORT_LIVED_CERTIFICATE validity bound; it never consults the service-affiliated mode, so an ordinary API caller that creates a CA with `UsageMode=SERVICE_AFFILIATED` (plus `ServiceAffiliation`, which the create handler validates) can call IssueCertificate against it and is handed a signed certificate.

The crate already models this property of a CA and already gates one operation on it: `CertificateAuthorityRecord::is_service_affiliated()` exists in src/state/service_affiliation.rs and `CreateCertificateAuthorityAssociation` refuses with InvalidStateException when it is false. IssueCertificate is the operation the mode is actually about, and it is the one path that does not look at it.

## Evidence

Smithy, `CertificateAuthorityUsageMode$SERVICE_AFFILIATED` (`smithy_query(query="shape", shape="CertificateAuthorityUsageMode")`):

  "Only the Amazon Web Services service that the CA is affiliated with can issue certificates from it, on behalf of its resources."

and `ServiceAffiliation` (same query): "Only the Amazon Web Services service that the CA is affiliated with can issue certificates from it."

The crate quotes that very sentence at services/service-com-amazonaws-acmpca-acmprivateca/src/state/service_affiliation.rs:24-28:

    /// The `CertificateAuthorityUsageMode` member of a CA only its affiliated service issues
    /// from ...: "only the Amazon Web Services service that the CA is affiliated with can issue
    /// certificates from it, on behalf of its resources." (`CertificateAuthorityUsageMode$SERVICE_AFFILIATED`.)
    pub const USAGE_MODE_SERVICE_AFFILIATED: &str = "SERVICE_AFFILIATED";

and holds the helper at service_affiliation.rs:151-157:

    pub fn is_service_affiliated(&self) -> bool {
        self.usage_mode == USAGE_MODE_SERVICE_AFFILIATED
    }

Sibling that uses it — src/ops/create_certificate_authority_association.rs:211-213:

        if !record.is_service_affiliated() {
            return Err(invalid_state(crate::state::NOT_SERVICE_AFFILIATED_MESSAGE));
        }

The issuance path's only use of the usage mode — src/ops/issue_certificate.rs:551-558:

        if record.usage_mode == "SHORT_LIVED_CERTIFICATE"
            && !crate::state::names_ca_certificate_template(input.template_arn.as_deref())
            && window > crate::state::SHORT_LIVED_MAX_VALIDITY

`grep -n SERVICE_AFFILIATED src/` matches only state/service_affiliation.rs, ops/create_certificate_authority_association.rs and ops/types/shared_types.rs — never the issuance handler. No test issues a certificate from a service-affiliated CA (tests/all/private_ca_lifecycle.rs:3330 `service_affiliated_ca` is used only for the association tests).

## Steps to Reproduce

1. CreateCertificateAuthority with UsageMode=SERVICE_AFFILIATED and ServiceAffiliation={"ServiceAffiliationCode":"SOMECODE"}; wait for it to leave CREATING.
2. GetCertificateAuthorityCsr, IssueCertificate the root template against itself and ImportCertificateAuthorityCertificate so the CA is ACTIVE (the documented root activation).
3. Call IssueCertificate directly with an end-entity CSR, SigningAlgorithm and Validity.
4. Observe a 200 with a CertificateArn: the emulator issued from a CA whose usage mode says only its affiliated service may issue from it; nothing in the handler consults record.usage_mode for that mode.
