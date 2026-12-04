Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 2a0f43e7048464fbf6fdade60a24ea9ad9297deb

# CsrExtensions.SubjectInformationAccess never reaches the CSR the CA publishes

_Filed: 2026-12-04T07:54:18Z_
_Operation: CreateCertificateAuthority | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `2a0f43e7048464fbf6fdade60a24ea9ad9297deb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CertificateAuthorityConfiguration$CsrExtensions` is modelled with two members, `KeyUsage` and `SubjectInformationAccess`, and the shape's documentation says it "Describes the certificate extensions to be added to the certificate signing request (CSR)". The crate builds the CSR's `extensionRequest` attribute from that configuration, but `requested_extensions` reads ONLY `configured.key_usage`; `SubjectInformationAccess` is never encoded, so the PKCS#10 request `GetCertificateAuthorityCsr` hands out carries no Subject Information Access extension no matter what the create asked for, and a signing authority that answers the request never sees the path the CA asked to publish.

This is exactly the failure mode the module's own header says the code exists to prevent: "the configuration a CA was created with is what fills that attribute of the request the CA publishes … a configuration that never reached the request would be accepted and silently dropped." `KeyUsage` reaches the request; `SubjectInformationAccess` is accepted, echoed back by `DescribeCertificateAuthority` (the whole configuration is cloned into the wire shape), and otherwise dropped.

## Evidence

Smithy model (via smithy_query on services/service-com-amazonaws-acmpca-acmprivateca/smithy-model/com-amazonaws-acmpca-acmprivateca.json):
- `CsrExtensions` doc: "Describes the certificate extensions to be added to the certificate signing request (CSR)."
- `CsrExtensions$SubjectInformationAccess` (target `AccessDescriptionList`) doc: "For CA certificates, provides a path to additional information pertaining to the CA, such as revocation and policy. For more information, see Subject Information Access in RFC 5280."

The code that drops it — services/service-com-amazonaws-acmpca-acmprivateca/src/state/csr_extensions.rs:45-56:
```
/// The extensions `csr_extensions` asks for, in the order the shape states its members, or
/// `None` when it asks for none.
fn requested_extensions(csr_extensions: Option<&CsrExtensions>) -> Option<Extensions> {
    let configured = csr_extensions?;
    let extensions: Extensions = configured
        .key_usage
        .as_ref()
        .and_then(key_usage_extension)
        .into_iter()
        .collect();
    (!extensions.is_empty()).then_some(extensions)
}
```

The module's own stated rule — src/state/csr_extensions.rs:5-11:
```
//! `CertificateAuthorityConfiguration$CsrExtensions` "Describes the certificate extensions
//! to be added to the certificate signing request (CSR)", and a PKCS#10 request states the
//! extensions it asks for in its `extensionRequest` attribute (RFC 2985 section 5.4.2). So
//! the configuration a CA was created with is what fills that attribute of the request the
//! CA publishes ([`super::derive_csr_pem`]): the signing authority that answers the request
//! reads the key purposes out of it, and a configuration that never reached the request
//! would be accepted and silently dropped.
```

Test coverage: tests/all/ca_csr_extensions.rs covers only the nine `KeyUsage` bits (`const BITS` at lines 44-54, module doc lines 14-17); grepping the whole suite for `SubjectInformationAccess` returns no matches, so nothing pins the omission.

## Steps to Reproduce

1. CreateCertificateAuthority with CertificateAuthorityConfiguration.CsrExtensions = {"KeyUsage": {"KeyCertSign": true}, "SubjectInformationAccess": [{"AccessMethod": {"AccessMethodType": "CA_REPOSITORY"}, "AccessLocation": {"UniformResourceIdentifier": "http://example.test/ca"}}]}
2. Wait for the CA to settle to PENDING_CERTIFICATE
3. Call GetCertificateAuthorityCsr and DER-decode the returned PKCS#10 request
4. Inspect its pkcs-9-at-extensionRequest (1.2.840.113549.1.9.14) attribute: it holds only the keyUsage extension (2.5.29.15); no subjectInfoAccess extension (2.5.29.32.1 / id-pe-subjectInfoAccess 1.3.6.1.5.5.7.1.11) is present
5. DescribeCertificateAuthority still echoes the SubjectInformationAccess the create supplied, so the value was accepted but has no effect
