Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 77ebd325a3bd45e47ba9135ff434e01a99e7ca24

# Export failure is stamped on the record without a status guard, so GetExport reports failureCode on a PENDING export and can report it on a SUCCEEDED one

_Filed: 2026-12-07T04:31:33Z_
_Operation: StartDomainExport | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `77ebd325a3bd45e47ba9135ff434e01a99e7ca24`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

After `run_export` answers that the object store refused the write, `StartDomainExport` records the failure on the stored record unconditionally. Two defects follow from the missing status guard:

1. The record is still `PENDING` at that moment (the status spans are only just being counted from here), so a `GetExport` issued inside the `IN_PROGRESS_SPAN` window reports `exportStatus: PENDING` together with `failureCode`/`failureMessage` — the crate's own record documentation says both members are "Set when the export reaches `FAILED`", and the crate's own test states the rule as "failureCode belongs to a FAILED export".

2. The sibling write in the very same lock block, `count_export_moves_from`, guards itself with `if export.export_status != STATUS_PENDING { return; }`, while `record_export_failure` has no such guard. If the write took longer than `SUCCEEDED_SPAN` (700 ms) and any concurrent `GetExport`/`ListExports`/`StartDomainExport` ran `settle_all` in that window, the record has already moved to `SUCCEEDED` with `exportManifest`/`exportDataCutoffTime` set; `record_export_failure` then stamps `failureCode`/`failureMessage` onto that terminal record, and `settle` never revisits a terminal status. The export then reports SUCCEEDED (plus a manifest and `itemsCount`) for data that was never written — the refusal is turned into a success — in direct contradiction of `settle`'s own comment that an export that could not write its data "encountered an error rather than completing successfully" and of the field doc "An export whose data was written has no failure to report".

## Evidence

Handler, no status condition on the failure write — services/service-com-amazonaws-simpledbv2-simpledbv2/src/ops/start_domain_export.rs:408-419:
```
            let mut store = state.lock();
            store.count_export_moves_from(&export_arn, ::std::time::SystemTime::now());
            if let Some(failure) = &refused {
                ...
                store.record_export_failure(&export_arn, failure);
            }
```
The guarded sibling in the same block — src/state.rs:595-604:
```
    pub fn count_export_moves_from(&mut self, export_arn: &str, from: SystemTime) {
        let Some(export) = self.exports.get_mut(export_arn) else { return; };
        if export.export_status != STATUS_PENDING { return; }
```
The unguarded one — src/state.rs:613-622:
```
    pub fn record_export_failure(&mut self, export_arn: &str, failure: &domain_export_run::ExportFailure) {
        if let Some(export) = self.exports.get_mut(export_arn) {
            export.failure_code = Some(failure.code.clone());
            export.failure_message = Some(failure.message.clone());
        }
    }
```
The rule the crate states for those members — src/state.rs:206-208: "/// Set when the export reaches `FAILED`: the Amazon S3 answer its own run was refused with ([`domain_export_run`]). An export whose data was written has no failure to report, so the honest answer for both failure members is absent."
And src/state.rs:229-239 (`settle`): "a run the object store refused leaves the failure it was refused with on the record, and an export that could not write its data encountered an error rather than completing successfully" — but the branch is only consulted while the status is still `IN_PROGRESS`:
```
        if self.export_status == STATUS_IN_PROGRESS && now >= self.succeeded_due_at {
            if self.failure_code.is_some() { self.export_status = STATUS_FAILED.to_string(); return; }
```
Test coverage that states the rule but never exercises a refused write: tests/all/domain_export_lifecycle.rs:484-490:
```
        for failure_member in ["failureCode", "failureMessage"] {
            assert!(fetched.get(failure_member).is_none(),
                "case {}: {failure_member} belongs to a FAILED export, got {fetched:?}", case.name);
```

## Steps to Reproduce

1. Symptom 1: with an emulator that also serves Amazon S3, create a SimpleDB domain, then call StartDomainExport with `s3Bucket` naming a bucket that does not exist, so `run_export` answers `ExportFailure::no_such_bucket` (src/state/domain_export_run.rs:358-360).
2. Immediately call GetExport with the returned `exportArn` (inside the 400 ms IN_PROGRESS span).
3. Observe `exportStatus: PENDING` returned together with `failureCode: "NoSuchBucket"` and a `failureMessage`, although the crate documents both members as "Set when the export reaches FAILED".
4. Symptom 2: arrange for the S3 write loop in `run_export` to take longer than SUCCEEDED_SPAN (700 ms) and to end in a refusal (absent bucket / denied write), while a second request (GetExport, ListExports or another StartDomainExport) runs `settle_all` after the 700 ms mark.
5. Call GetExport afterwards: the record reports `exportStatus: SUCCEEDED` with `exportManifest`, `itemsCount` AND `failureCode`/`failureMessage`, i.e. success for an export whose objects were never written.
