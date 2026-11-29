Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: healthlake.fhir-export-job-on-deleted-datastore-rejected
Issue-Shape-Id: com.amazonaws.healthlake#HealthLake
Issue-Key: healthlake.fhir-export-job-on-deleted-datastore-rejected|run#39|AssertionError|assert got == ("AccessDeniedException", "Specified datastore is not active."), (
Issue-Commit: f8705b5effbf956744cfba18c2e2cb8149c3403c

# HealthLake StartFHIRExportJob on a DELETED datastore answers ResourceNotFoundException instead of AccessDeniedException "Specified datastore is not active."

> _Note: this issue was identified against the code base at commit `f8705b5effbf956744cfba18c2e2cb8149c3403c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartFHIRExportJob

## Description
Cause 1 of 1: the data-store action gate classifies the terminal DELETED status as "gone" and refuses an export start as a not-found, where AWS refuses it as a datastore that is not active. Failing check: healthlake.fhir-export-job-on-deleted-datastore-rejected.

AWS: StartFHIRExportJob models AccessDeniedException (HTTP 403), FailedDependencyException (424), InternalServerException (500), ResourceNotFoundException (404), ThrottlingException (429) and ValidationException (400) (Smithy: com.amazonaws.healthlake#StartFHIRExportJob errors; AccessDeniedException doc "Access is denied. Your account is not authorized to perform this operation.", ResourceNotFoundException doc "The requested data store was not found."). The model does not state which refusal a DELETED-but-still-described data store earns, so this is recorded behavior only: the recording shows that after DeleteFHIRDatastore settles, DescribeFHIRDatastore still reports the record with DatastoreStatus 'DELETED' (the check asserts that and it passes), and a StartFHIRExportJob against that same DatastoreId is refused with error code AccessDeniedException and the message "Specified datastore is not active." — that message is fixed text in full: it quotes neither the requested DatastoreId, nor the ARN, nor the status the record is in, so there is no variable part to fill from the request or from state. Hypothesis (not stated by the model or the recording): the record still exists, so the service does not treat the start as naming a missing resource; it treats it as an unusable, non-ACTIVE resource.

Emulator: the same start is refused with ResourceNotFoundException and the message "Could not find specified datastore." — a different error code (HTTP 404 rather than 403) and a different fixed message. The classification comes from the ONE shared status partition behind every data-store action gate in this crate, which maps the terminal DELETED status to a 'Gone' refusal carrying the not-found sentence; the export handler then wraps that 'Gone' refusal in ResourceNotFoundException. The handler's own comment already records that a real run answers this case as a store that is not active, and defers the change to an issue owning the whole partition — this is that issue. The 'not active' sentence the service needs is already defined in state as the constant used by the operations that draw a single ACTIVE/not-ACTIVE line (UpdateFHIRDatastore, StartFHIRImportJob), so the wording exists and only the DELETED arm's classification and the export handler's chosen error shape diverge.

Why: a client cannot tell a deleted data store from one that never existed. Code that retries or re-creates on 404 ("the id is wrong / the store is gone, provision a new one") takes that branch for a store the service still describes as DELETED, while a client that keys on 403/AccessDeniedException — the branch AWS puts this in, and the branch that means "the target is not in a usable state / not permitted right now" — never fires. The status code also differs (404 vs 403), so SDK retry and error-classification layers that key on status diverge too, and a caller that polls DescribeFHIRDatastore (which still answers DELETED) sees an inconsistent story between the describe and the start.

Fix: the data-store action gate in this service's state (the shared status partition that classifies a status into a transition refusal or a gone refusal) must stop classifying the terminal DELETED status as gone/not-found for the export action, and the StartFHIRExportJob handler's refusal mapping must carry that non-ACTIVE refusal on AccessDeniedException (403) with the service's existing 'not active' sentence rather than on ResourceNotFoundException (404). ResourceNotFoundException stays for a DatastoreId the registry holds no record for at all — that path is exercised and passing and must not change. Because the partition is shared, the fix should keep every data-store action gate agreeing on the DELETED classification rather than special-casing the export handler alone.

Traces: healthlake.fhir-export-job-on-deleted-datastore-rejected — provisions a datastore to ACTIVE, runs one export that COMPLETES, deletes the datastore, waits until it settles at DELETED, then starts a second export and asserts the refusal. Code citations: services/service-com-amazonaws-healthlake-healthlake/src/state.rs lines 1010-1022 (gate_action, DELETED -> DatastoreRefusal::Gone(DATASTORE_NOT_FOUND_MESSAGE)), line 183 (DATASTORE_NOT_FOUND_MESSAGE), line 292 (DATASTORE_NOT_ACTIVE_MESSAGE, the wording AWS uses here); services/service-com-amazonaws-healthlake-healthlake/src/ops/start_fhir_export_job.rs lines 356-381 (gate_datastore maps Gone -> ResourceNotFoundException; the comment at lines 369-371 defers this very change) and lines 11-16 of the module doc, which states the DELETED-is-not-found rule that must be revised.

## Evidence
Check: healthlake.fhir-export-job-on-deleted-datastore-rejected (mismatch).

Sequence: CreateFHIRDatastore -> settles ACTIVE -> StartFHIRExportJob (COMPLETED, objects written) -> DeleteFHIRDatastore -> DescribeFHIRDatastore settles at DatastoreStatus 'DELETED' (asserted, passes) -> StartFHIRExportJob with the same DatastoreId and a fresh ClientToken.

Expected (recorded AWS): refusal with Error.Code = "AccessDeniedException" (HTTP 403) and Error.Message = "Specified datastore is not active." — the whole message is fixed text; no part of it is taken from the request or from state.

Actual (emulator): refusal with Error.Code = "ResourceNotFoundException" (HTTP 404) and Error.Message = "Could not find specified datastore."

Assertion as reported:
  AssertionError: starting an export on the datastore after it reached 'DELETED' answered ('ResourceNotFoundException', 'Could not find specified datastore.')
  at check_healthlake_fhir_export_job_on_deleted_datastore_rejected.py line 211:
  assert got == ("AccessDeniedException", "Specified datastore is not active.")

The later assertion that the refused export wrote nothing under its output prefix was never reached; the only divergence observed is the refusal's error code, HTTP status and message. The DELETED datastore is still described by DescribeFHIRDatastore, so the record exists and a not-found answer contradicts the emulator's own describe.

## Steps to Reproduce
1. CreateFHIRDatastore (DatastoreTypeVersion R4) and poll DescribeFHIRDatastore until DatastoreStatus is ACTIVE.
2. StartFHIRExportJob against it with an S3 OutputDataConfig and a DataAccessRoleArn; poll DescribeFHIRExportJob until COMPLETED (this part passes and confirms the datastore was usable).
3. DeleteFHIRDatastore for that DatastoreId; poll DescribeFHIRDatastore until DatastoreStatus is DELETED (the record is still described).
4. Call StartFHIRExportJob again with the same DatastoreId, a different output prefix and a fresh ClientToken.
5. Observe the refusal: the emulator answers HTTP 404 ResourceNotFoundException "Could not find specified datastore."; AWS answers HTTP 403 AccessDeniedException "Specified datastore is not active."
6. Re-replay healthlake.fhir-export-job-on-deleted-datastore-rejected to confirm a fix.
