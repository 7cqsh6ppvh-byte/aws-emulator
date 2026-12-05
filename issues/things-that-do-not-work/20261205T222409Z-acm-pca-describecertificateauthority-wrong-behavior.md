Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e89ba01db85cb4ae004e69a1cec20db2bcf3fb79

# A CA whose own certificate's NotAfter has passed keeps reporting ACTIVE: no path ever moves a CA into EXPIRED

_Filed: 2026-12-05T22:24:09Z_
_Operation: DescribeCertificateAuthority | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e89ba01db85cb4ae004e69a1cec20db2bcf3fb79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CertificateAuthorityRecord::settle` is this crate's one materialiser of the status changes "the clock already owed", and it implements exactly one transition: CREATING -> `settles_to`. Nothing in `src/` ever assigns `STATUS_EXPIRED`, even though the record stores the `NotAfter` of the certificate the CA was activated with and reports it on every describe. So after that instant passes, `DescribeCertificateAuthority` keeps reporting `Status: ACTIVE` beside a `NotAfter` in the past, and the CA stays in the status matrix of an active CA: it is not in `DELETABLE_STATUSES` as ACTIVE, so `DeleteCertificateAuthority` refuses it with `InvalidStateException` until the caller first disables it, where an EXPIRED CA is deletable outright; and `IssueCertificate` answers the validity-exceeds-the-CA refusal rather than the state refusal.

This contradicts the rule this crate states about itself in two places: `UpdateCertificateAuthority` refuses a caller-assigned `Status` outside ACTIVE/DISABLED on the stated ground that every other member of the enum is "a status the service itself moves a CA into (a creation settling, a certificate expiring, a deletion, a failed create)", and `REVOCABLE_STATUSES`' doc reasons about a CA resting in EXPIRED as one that "cannot sign with it any more". No code makes the first of those true. The test suite can only reach the status by writing the store directly (`record.status = status.to_string();`), which is the symptom: there is no API sequence that produces an EXPIRED CA.

## Evidence

The only clock-owed transition the crate materialises — `services/service-com-amazonaws-acmpca-acmprivateca/src/state.rs:1356-1367`:
```
impl CertificateAuthorityRecord {
    /// Materialise the status change the clock already owed at `now`.
    ///
    /// A reporting operation may call this: the transition was due at `settles_at`
    /// whether or not anybody called, so applying it changes nothing a later caller
    /// could have seen differently.
    pub fn settle(&mut self, now: SystemTime) {
        if self.status == STATUS_CREATING && now >= self.settles_at {
            self.status = self.settles_to.clone();
            self.last_state_change_at = self.settles_at;
        }
    }
```
The rule the crate states about who moves a CA into EXPIRED — `src/ops/update_certificate_authority.rs:202-207`:
```
        // "You can disable a private CA that is in the ACTIVE state or make a CA that is
        // in the DISABLED state active again": those two transitions are the whole of
        // what this call performs, so the statuses it puts a CA into are exactly
        // `UPDATABLE_STATUSES`. Every other member of the enum is a status the service
        // itself moves a CA into (a creation settling, a certificate expiring, a deletion,
        // a failed create), never one a caller assigns.
```
and the same assumption in the state module — `src/state.rs:263-266`:
```
/// Every other status either has no certificate of its own yet
/// (`CREATING`, `PENDING_CERTIFICATE`), cannot sign with it any more (`EXPIRED`,
/// `FAILED`), or is waiting to be restored (`DELETED`).
pub const REVOCABLE_STATUSES: &[&str] = &[STATUS_ACTIVE, STATUS_DISABLED];
```
But `STATUS_EXPIRED` is only ever DEFINED and listed, never assigned, anywhere in `src/` (grep for `STATUS_EXPIRED` in the crate's `src/` returns exactly `src/state.rs:99` the constant and `src/state.rs:110` its entry in `DELETABLE_STATUSES`), while the describe reports the stored window beside the stale status — `src/state.rs:1484-1486`:
```
            status: Some(self.status.clone()),
            not_before: self.not_before.map(to_date_time),
            not_after: self.not_after.map(to_date_time),
```
which `ImportCertificateAuthorityCertificate` fills from the certificate itself — `src/ops/import_certificate_authority_certificate.rs:379-381`:
```
            let (not_before, not_after) = crate::state::certificate_validity_window(&presented);
            record.not_before = Some(not_before);
            record.not_after = Some(not_after);
```
Test coverage: the suite can only reach the status by writing the store behind the API — `tests/all/delete_certificate_authority.rs:100` (`record.status = status.to_string();`) and `tests/all/restore_certificate_authority.rs:71` — and `tests/all/certificate_revocation.rs:450-458` tabulates behaviour FOR an EXPIRED CA built that way, so nothing pins the absence of the transition.

## Steps to Reproduce

1. CreateCertificateAuthority with CertificateAuthorityType=ROOT; poll DescribeCertificateAuthority until Status=PENDING_CERTIFICATE
2. GetCertificateAuthorityCsr, then IssueCertificate on the same CA with that CSR, TemplateArn=arn:aws:acm-pca:::template/RootCACertificate/V1 and Validity={Type: ABSOLUTE, Value: <epoch seconds a few seconds from now>}
3. GetCertificate for the issued ARN and ImportCertificateAuthorityCertificate it, so the CA becomes ACTIVE with NotAfter a few seconds away
4. Wait past that instant, then call DescribeCertificateAuthority: Status is still ACTIVE while NotAfter is in the past
5. Call DeleteCertificateAuthority on it: refused with InvalidStateException ("The certificate authority is not in a valid state for deletion."), because the CA is still ACTIVE rather than EXPIRED, which DELETABLE_STATUSES admits
