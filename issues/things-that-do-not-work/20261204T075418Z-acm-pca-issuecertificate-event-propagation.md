Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: 2a0f43e7048464fbf6fdade60a24ea9ad9297deb

# Managed issuance publishes no AWS/ACMPrivateCA Success/Time datapoints, for a reason the code contradicts

_Filed: 2026-12-04T07:54:18Z_
_Operation: IssueCertificate | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `2a0f43e7048464fbf6fdade60a24ea9ad9297deb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A certificate a certificate manager has a private CA sign goes through `issue_through_certificate_authority`, which signs through the same `sign_issued_certificate` path as the `IssueCertificate` handler and records the certificate under the CA. The handler path then publishes the CA's CloudWatch series (`publish_completed_issuance`), but the managed path does not, so a CA's `Success` and `Time` series under `AWS/ACMPrivateCA` undercount: issuances that CA served are missing from the series a client graphs or alarms on.

The module states a reason for not publishing — that the series is "reached through a request context this path has none of" — and that reason is false for the metrics: `publish_completed_issuance` takes only `engine: &Eng`, never an `OperationContext`, and `issue_through_certificate_authority` already holds exactly that `engine` with the same trait bounds. (It is true for the CRL publication beside it, which does take `ctx`.) So the one justification the crate records for the gap is contradicted by the signature of the function it is about.

## Evidence

The stated reason — services/service-com-amazonaws-acmpca-acmprivateca/src/state/managed_issuance.rs:23-28:
```
//! What the HANDLER path does beside the issuance itself is not performed here: the
//! `IssueCertificate` idempotency index belongs to that operation's token, and the CRL
//! publication and the CloudWatch issuance series are reached through a request context
//! this path has none of. The certificate itself, which is what a relying party verifies,
//! is identical — it is minted by the one [`CertificateAuthorityRecord::sign_issued_certificate`]
//! both paths go through.
```

The function that reason is about takes no context — src/state/issuance_metrics.rs:98-102:
```
pub fn publish_completed_issuance<Eng: Send + Sync + 'static>(
    engine: &Eng,
    certificate_authority_arn: &str,
    took: Duration,
) {
```
…and the managed path already holds that engine — src/state/managed_issuance.rs:151-158:
```
pub fn issue_through_certificate_authority<
    Eng: ::std::marker::Send + ::std::marker::Sync + 'static,
>(
    engine: &Eng,
    certificate_authority_arn: &str,
    request: &ManagedIssuanceRequest<'_>,
    now: SystemTime,
) -> Result<ManagedIssuance, ManagedIssuanceRefusal> {
```

The handler path that does publish — src/ops/issue_certificate.rs:272-279:
```
        if let Some(certificate_authority_arn) = &issuance.completed_by {
            crate::state::publish_completed_issuance(
                &*self.engine,
                certificate_authority_arn,
                requested_at.elapsed(),
            );
        }
```

The series is documented as accounting for every issuance the CA serves — src/state/issuance_metrics.rs:16-21: "So one issuance request contributes one `Time` observation and one observation of its outcome: a request the CA completes is a `Success` … Each series belongs to the certificate authority that served the request".

Test coverage: tests/all/issuance_metrics.rs exercises only the `IssueCertificate` handler path; no test covers the managed path's contribution to the series.

## Steps to Reproduce

1. Create and activate a private CA so it is ACTIVE
2. Call IssueCertificate once directly against it
3. Have the certificate manager request a certificate from the same CA, so `issue_through_certificate_authority` signs one (the certificate is recorded under the CA and GetCertificate resolves it)
4. Call CloudWatch GetMetricStatistics for namespace AWS/ACMPrivateCA, metric Success, dimension CertificateAuthorityArn=<the CA>
5. The sum is 1, not 2: the managed issuance the CA served contributed no Success and no Time datapoint
