Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 188f6c136b080662f6e68f2ad9dec373f95eaef7

# The root-CA self-signing gate matches only the bare RootCACertificate spelling, so the passthrough and blank root CA templates can never activate a root CA

_Filed: 2026-12-05T01:39:19Z_
_Operation: IssueCertificate | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `188f6c136b080662f6e68f2ad9dec373f95eaef7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`IssueCertificate` answers a CA that does not hold a certificate yet for exactly one issuance: a ROOT CA signing its OWN certification request under "the root CA certificate template". Which template that is is decided in TWO places in this crate, and they disagree.

`CertificateAuthorityRecord::signs_its_own_root_certificate` requires the request's `TemplateArn` to contain the literal segment `:template/RootCACertificate/`. The crate's own template-kind classifier, `crate::state::names_ca_certificate_template`, instead matches the KIND portion of the name (`contains("RootCACertificate")`) and its documentation states explicitly that the `_APIPassthrough` / `_APICSRPassthrough` and `Blank…` variants "still define the certificate of a CA". `ROOT_CA_CERTIFICATE_TEMPLATE`'s own doc says the segment is matched "because ... the rule is about which KIND of certificate was asked for" — but the segment it spells excludes every variant of that kind, because `:template/RootCACertificate_APIPassthrough/V1` does not contain `:template/RootCACertificate/`.

Consequence: a ROOT CA in `PENDING_CERTIFICATE` that asks to sign its own CSR under `arn:aws:acm-pca:::template/RootCACertificate_APIPassthrough/V1` (or any `BlankRootCACertificate…` variant) is refused `InvalidStateException` with `ISSUANCE_INVALID_STATE_MESSAGE` instead of being issued its self-signed root certificate. Those variants are the only way an `ApiPassthrough` reaches a certificate (`applied_api_passthrough` applies the member only under a passthrough template), so a root CA whose own certificate is meant to carry API-supplied content can never be activated at all: the only path to its certificate is the one spelling the gate accepts, which ignores `ApiPassthrough`.

The same handler already treats the wider classifier as the authority on "the CA's own activation certificate" for the usage-mode rule, which is what makes the two gates' disagreement internal to one operation.

## Evidence

The narrow gate — `services/service-com-amazonaws-acmpca-acmprivateca/src/state.rs:1534-1543`:
```
    pub fn signs_its_own_root_certificate(
        &self,
        template_arn: Option<&str>,
        certification_request: &[u8],
    ) -> bool {
        self.status == STATUS_PENDING_CERTIFICATE
            && self.ca_type == CA_TYPE_ROOT
            && template_arn.is_some_and(|arn| arn.contains(ROOT_CA_CERTIFICATE_TEMPLATE))
            && self.is_own_certification_request(certification_request)
    }
```
the constant it matches, and the rule its doc states — `src/state.rs:242-246`:
```
/// The `TemplateArn` segment of the certificate template that produces a ROOT CA's own
/// certificate: `arn:aws:acm-pca:::template/RootCACertificate/V1` and any later version of
/// it. Matched as the segment rather than as a whole ARN, because the version is the
/// template's own and the rule is about which KIND of certificate was asked for.
pub const ROOT_CA_CERTIFICATE_TEMPLATE: &str = ":template/RootCACertificate/";
```
the crate's own kind classifier, which contradicts that narrowing — `src/state/certificate_templates.rs:209-219`:
```
/// The KIND portion of the template's name is what says so: the `RootCACertificate` and
/// `SubordinateCACertificate` kinds define a CA certificate, including their `Blank…`
/// variants, which take the rest of their content from an `ApiPassthrough` but still define
/// the certificate of a CA. ...
pub fn names_ca_certificate_template(template_arn: Option<&str>) -> bool {
    template_arn.and_then(template_name).is_some_and(|name| {
        name.contains(ROOT_CA_TEMPLATE_KIND) || name.contains(SUBORDINATE_CA_TEMPLATE_KIND)
    })
}
```
the refusal the narrow gate produces — `src/ops/issue_certificate.rs:400-411`:
```
        let serves_as_an_issuer = record.status == crate::state::STATUS_ACTIVE;
        ...
        if !serves_as_an_issuer
            && !record.signs_its_own_root_certificate(input.template_arn.as_deref(), &input.csr)
        {
            return Err(IssueCertificateErrorModeled::InvalidStateException(
```
and the SAME handler relying on the wide classifier for "the documented activation of a short-lived-mode CA" — `src/ops/issue_certificate.rs:546-553`:
```
        // A request under a CA-certificate template
        // ([`crate::state::names_ca_certificate_template`]) therefore carries the validity
        // it asks for whatever the issuing CA's usage mode is.
        if record.usage_mode == "SHORT_LIVED_CERTIFICATE"
            && !crate::state::names_ca_certificate_template(input.template_arn.as_deref())
```
Test coverage: the suite names the excluded spellings as root CA certificate templates — `tests/all/short_lived_ca_certificate_validity.rs:54-60`:
```
/// The same root CA certificate, taking the rest of its content from the API.
const ROOT_CA_PASSTHROUGH_TEMPLATE: &str =
    "arn:aws:acm-pca:::template/RootCACertificate_APIPassthrough/V1";

/// A blank root CA certificate whose name says it defines critical basic constraints.
const BLANK_ROOT_CA_TEMPLATE: &str = "arn:aws:acm-pca:::template/\
                                      BlankRootCACertificate_PathLen2_CriticalBasicConstraints_APIPassthrough/V1";
```
but exercises them only against an ACTIVE CA (`tests/all/short_lived_ca_certificate_validity.rs:415-426`), and `tests/all/root_ca_self_signing.rs:87-104` varies only the bare `RootCACertificate/V1` spelling, so no test pins the refusal of the variants.

## Steps to Reproduce

1. CreateCertificateAuthority with CertificateAuthorityType=ROOT; poll DescribeCertificateAuthority until Status=PENDING_CERTIFICATE
2. GetCertificateAuthorityCsr to read the CA's own certification request
3. IssueCertificate on that CA with its own Csr, Validity {Type: YEARS, Value: 10} and TemplateArn=arn:aws:acm-pca:::template/RootCACertificate_APIPassthrough/V1 (with any ApiPassthrough) -> InvalidStateException, "The certificate authority is not in a valid state for issuing certificates"
4. Repeat with TemplateArn=arn:aws:acm-pca:::template/BlankRootCACertificate_PathLen2_CriticalBasicConstraints_APIPassthrough/V1 -> the same InvalidStateException
5. Repeat with TemplateArn=arn:aws:acm-pca:::template/RootCACertificate/V1 -> 200 with a CertificateArn, showing only the bare spelling passes the gate
6. The CA therefore cannot be activated with any certificate carrying ApiPassthrough content, although applied_api_passthrough only applies that member under the refused template variants
