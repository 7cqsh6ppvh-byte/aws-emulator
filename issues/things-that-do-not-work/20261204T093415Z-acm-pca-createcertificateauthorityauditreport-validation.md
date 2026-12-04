Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 94eda5052338412a406f6da75acf1fc85c080cbb

# CreateCertificateAuthorityAuditReport accepts an unlimited number of reports per CA, though the operation documents one report every 30 minutes and this crate's own suites say production refuses it

_Filed: 2026-12-04T09:34:14Z_
_Operation: CreateCertificateAuthorityAuditReport | Class: validation_

> _Note: this issue was identified against the code base at commit `94eda5052338412a406f6da75acf1fc85c080cbb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The operation's Smithy documentation closes with a note stating the rule: one report per CA every 30 minutes. The handler enforces nothing of the kind — it mints a report id, deposits the object and records the report, without ever looking at `record.audit_reports` to see when the CA last produced one; `record_audit_report` only trims the vector to the per-CA ceiling. So any number of back-to-back CreateCertificateAuthorityAuditReport calls on one CA all answer 200, each with a new AuditReportId and S3Key, and each writing another object into the bucket.

This is also an inconsistency inside the crate rather than a judgement call: two of this crate's own test modules state the rule as a real constraint and deliberately give every report row a CA of its own because of it, while a third module asks ONE CA for a second report in the same instant and asserts success — which is only possible because the handler ignores the documented interval. The operation models RequestInProgressException ("Your request is already in progress.") and InvalidStateException, so the refusal has a modelled channel; this issue does not prescribe which.

## Evidence

Smithy model (smithy_query query="doc" shape="com.amazonaws.acmpca#CreateCertificateAuthorityAuditReport"), final note:
  "You can generate a maximum of one report every 30 minutes."

Handler — the report is recorded with no check on when the CA last produced one, services/service-com-amazonaws-acmpca-acmprivateca/src/ops/create_certificate_authority_audit_report.rs:240-251:
```
        let Some(record) = state.certificate_authority_mut(&arn, now) else {
            return Err(ca_not_found());
        };
        record.record_audit_report(crate::state::AuditReportRecord {
            id: report_id.clone(),
            s3_bucket_name: deposit.bucket,
            s3_key: deposit.key.clone(),
            created_at: now,
```
and the only thing `record_audit_report` does beside pushing, src/state/audit_reports.rs:268-273:
```
    pub fn record_audit_report(&mut self, report: AuditReportRecord) {
        self.audit_reports.push(report);
        while self.audit_reports.len() > MAX_AUDIT_REPORTS_PER_CA {
            self.audit_reports.remove(0);
        }
    }
```
The build-side check (src/ops/create_certificate_authority_audit_report.rs:285-299) only refuses a CA that holds no certificate of its own; nothing reads `record.audit_reports` at all.

The crate's own statements of the rule — tests/all/certificate_authority_audit_reports.rs:232-234:
```
/// Each format goes to a CA of its own: this operation's documentation publishes a limit of
/// one report per CA every 30 minutes, so a suite that asked one CA for two reports in the
/// same instant would be asserting on a call production refuses.
```
and tests/all/audit_report_deposits.rs:18-20:
```
//! there are to report (none, one, several). Each row is a CA of its own: this operation's
//! documentation publishes a limit of one report per CA every 30 minutes, so asking one CA
//! for two reports in the same instant would assert on a call production refuses.
```
against the suite that depends on the limit not existing — tests/all/audit_report_key_use.rs:281-302 issues a certificate and immediately asks the SAME CA for a second report ("// A second report states the rows of the first plus whatever the CA signed in between" ... `let second = report_rows(&emulator, case, &arn).await;`) and asserts it succeeded with one extra row.

## Steps to Reproduce

1. Create a CA, activate it (import its certificate), and create an S3 bucket for reports.
2. Call CreateCertificateAuthorityAuditReport for that CA with S3BucketName=<bucket>, AuditReportResponseFormat=JSON. Note the AuditReportId and S3Key.
3. Call CreateCertificateAuthorityAuditReport again for the SAME CA immediately afterwards.
4. Observe HTTP 200 with a second AuditReportId and S3Key, and a second object written to the bucket, although the operation documents "You can generate a maximum of one report every 30 minutes." — and although two of this crate's suites state that such a call is one production refuses.
