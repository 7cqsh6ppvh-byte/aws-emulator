Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 2a0f43e7048464fbf6fdade60a24ea9ad9297deb

# CreateCertificateAuthorityAuditReport writes a report (and an S3 object) for a DELETED certificate authority

_Filed: 2026-12-04T07:54:18Z_
_Operation: CreateCertificateAuthorityAuditReport | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `2a0f43e7048464fbf6fdade60a24ea9ad9297deb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`build_report` gates only on whether the CA ever imported a certificate (`record.ca_certificate_pem.is_none()`). A CA that `DeleteCertificateAuthority` withdrew from service keeps `ca_certificate_pem`, so for a `DELETED` CA the handler goes on to deposit the report object in S3 and then WRITES to the CA record (`record.record_audit_report(...)`), answering 200 with an `AuditReportId` and `S3Key`.

That is inconsistent two ways inside this crate:

1. The refusal it does raise uses the shared sentence `not_in_state_to_have_issued_message`, whose own documentation says it is the answer for "a CA that reaches none of its certificates at all ([`STATUSES_SERVING_NO_CERTIFICATE`])" — and that constant names `DELETED`. The handler borrows the sentence but applies a different, narrower predicate than the `serves_no_certificate()` helper its siblings (`GetCertificate`, `RevokeCertificate`) call for exactly this sentence.
2. It writes to what a `DELETED` CA holds, which this crate elsewhere refuses: `TagCertificateAuthority`, `UntagCertificateAuthority` and `PutPolicy` all call `record.is_deleted()` and answer `InvalidStateException` with `DELETED_INVALID_STATE_MESSAGE`. Unlike `CreatePermission`/`DeletePermission`/`DeletePolicy`, this handler carries no comment justifying the divergence.

## Evidence

The only state gate — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/create_certificate_authority_audit_report.rs:285-299:
```
        // "Creates an audit report that lists every time that your CA private key is used
        // to issue a certificate." (this operation's docs.) A CA that has not been given a
        // certificate of its own has signed nothing with that key and has no audit
        // information to report, which is the state refusal this service answers about a
        // CA that could not have issued the certificates a request is about.
        if record.ca_certificate_pem.is_none() {
            return Err(
                CreateCertificateAuthorityAuditReportErrorModeled::InvalidStateException(
                    InvalidStateException {
                        message: Some(crate::state::not_in_state_to_have_issued_message(arn)),
```
…and the write it then performs — same file:240-251:
```
        let Some(record) = state.certificate_authority_mut(&arn, now) else {
            return Err(ca_not_found());
        };
        record.record_audit_report(crate::state::AuditReportRecord {
```

The documented meaning of the sentence it borrows — src/state.rs:286-293:
```
/// It is about the AUTHORITY, so it answers a request that names one of a CA's certificates
/// where the authority's status is what stands in the way of the action asked for: a
/// revocation signs and publishes with the CA's key ([`REVOCABLE_STATUSES`]), and a CA that
/// reaches none of its certificates at all ([`STATUSES_SERVING_NO_CERTIFICATE`]) is answered
/// for its own status before the certificate the request names is looked for.
```
with `pub const STATUSES_SERVING_NO_CERTIFICATE: &[&str] = &[STATUS_CREATING, STATUS_DELETED];` (src/state.rs:279).

The sibling that applies the predicate for the same sentence — src/ops/revoke_certificate.rs:264-268:
```
            if record.serves_no_certificate() {
                return Err(invalid_state(
                    crate::state::not_in_state_to_have_issued_message(&ca_arn),
                ));
            }
```

The crate's write-gate rule — src/ops/tag_certificate_authority.rs:229-239 (`if record.is_deleted() { ... DELETED_INVALID_STATE_MESSAGE ... }`), and the test that enumerates which writes are gated, tests/all/refusal_message_text.rs:133-139:
```
    // The mutations that write to what a CA holds and so are gated on its not being
    // deleted (`is_deleted` in `src/ops/`).
    let mutations = [
        "TagCertificateAuthority",
        "UntagCertificateAuthority",
        "PutPolicy",
    ];
```

Test coverage: tests/all/certificate_authority_audit_reports.rs:94-132 covers only CREATING and PENDING_CERTIFICATE; no row exercises a DELETED CA.

## Steps to Reproduce

1. CreateCertificateAuthority (ROOT), let it settle, self-sign and ImportCertificateAuthorityCertificate so it is ACTIVE
2. Create the S3 bucket named in the next step
3. UpdateCertificateAuthority Status=DISABLED, then DeleteCertificateAuthority (status is now DELETED)
4. Call TagCertificateAuthority on the CA: refused with InvalidStateException (deleted CAs are not writable)
5. Call CreateCertificateAuthorityAuditReport on the same DELETED CA: answers 200 with AuditReportId/S3Key, an object appears in the bucket, and DescribeCertificateAuthorityAuditReport resolves the new report
