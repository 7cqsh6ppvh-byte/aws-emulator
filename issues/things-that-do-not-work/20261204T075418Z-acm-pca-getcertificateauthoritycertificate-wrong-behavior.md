Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 2a0f43e7048464fbf6fdade60a24ea9ad9297deb

# GetCertificateAuthorityCertificate hands out a DELETED CA's certificate, and its state refusal describes a CSR

_Filed: 2026-12-04T07:54:18Z_
_Operation: GetCertificateAuthorityCertificate | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `2a0f43e7048464fbf6fdade60a24ea9ad9297deb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler's ONLY gate on the authority is whether a CA certificate was ever imported (`record.ca_certificate_pem`). Nothing checks the CA's lifecycle status, so a CA that `DeleteCertificateAuthority` withdrew from service (status `DELETED`, waiting inside its restoration window) still answers 200 with the certificate and chain it was activated with.

That contradicts this crate's own rule for which statuses serve a certificate: `STATUSES_SERVING_NO_CERTIFICATE` names `DELETED` as a status in which the CA reaches NONE of the certificates it holds, and the sibling read paths enforce it — `GetCertificate` calls `record.serves_no_certificate()`, `RevokeCertificate` calls it too, and `GetCertificateAuthorityCsr` refuses every status outside `PENDING_CERTIFICATE`/`ACTIVE` with `InvalidStateException`. Only this handler skips the gate, even though it models `InvalidStateException`.

The same branch also words its refusal about the wrong resource: the sentence it builds says the CA is "not in the correct state to have a certificate signing request", while this operation returns the CA's CERTIFICATE. The sibling CSR reader is the one whose sentence is about a certificate signing request, and the shared helper for this refusal (`not_in_state_to_have_issued_message`) words it about issued certificates. The handler's own comment above the branch claims the sentence is "the service's own for this refusal" — i.e. for a certificate read — which the sentence under it is not.

## Evidence

The only authority gate, with the mis-worded sentence — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/get_certificate_authority_certificate.rs:198-213:
```
        // Only a CA that has taken its certificate has one to return; before that the
        // CA is in a state that cannot answer this read. The sentence is the service's
        // own for this refusal, naming the CA it is about.
        let Some(certificate) = record.ca_certificate_pem.clone() else {
            return Err(
                GetCertificateAuthorityCertificateErrorModeled::InvalidStateException(
                    InvalidStateException {
                        message: Some(format!(
                            "The certificate authority {arn} is not in the correct state to have \
                             a certificate signing request."
                        )),
```

The crate's own rule it breaks — src/state.rs:265-279:
```
/// The `CertificateAuthorityStatus` members in which a private CA reaches NONE of the
/// certificates it could hold, so a request that names one of them is answered about the
/// AUTHORITY before the certificate it named is resolved at all.
...
/// Every OTHER status serves the certificates the CA holds, the one still waiting for its own
/// certificate included: such a CA holds the root certificate it signed for itself, and
/// serving a stored certificate needs no signing key at all.
pub const STATUSES_SERVING_NO_CERTIFICATE: &[&str] = &[STATUS_CREATING, STATUS_DELETED];
```

The sibling that applies it — src/ops/get_certificate.rs:214-218:
```
        if record.serves_no_certificate() {
            return Err(invalid_state(
                crate::state::not_in_state_to_have_issued_message(&ca_arn),
            ));
        }
```

The sibling whose sentence really is about a CSR — src/ops/get_certificate_authority_csr.rs:209-217:
```
            status => Err(GetCertificateAuthorityCsrErrorModeled::InvalidStateException(
                InvalidStateException {
                    message: Some(format!(
                        "the certificate authority {arn} is in state {status}, which cannot \
                         return a certificate signing request"
```

Test coverage: `tests/all/issued_certificate_reads.rs:89-91` pins `(STATUS_DELETED, false)` for the CA-certificate-serving table of `GetCertificate`; no test in `tests/all/` exercises `GetCertificateAuthorityCertificate` against a `DELETED` CA, and grepping the suite for "correct state to have a certificate signing request" finds no test pinning this handler's sentence.

## Steps to Reproduce

1. CreateCertificateAuthority (ROOT), wait for it to settle to PENDING_CERTIFICATE
2. IssueCertificate on its own CSR under template/RootCACertificate/V1, then ImportCertificateAuthorityCertificate so the CA is ACTIVE and holds a certificate
3. UpdateCertificateAuthority with Status=DISABLED, then DeleteCertificateAuthority (the CA now reads DELETED)
4. Call GetCertificate for a certificate the CA issued: refused with InvalidStateException (`serves_no_certificate`)
5. Call GetCertificateAuthorityCsr: refused with InvalidStateException
6. Call GetCertificateAuthorityCertificate for the same DELETED CA: answers 200 with Certificate and CertificateChain
