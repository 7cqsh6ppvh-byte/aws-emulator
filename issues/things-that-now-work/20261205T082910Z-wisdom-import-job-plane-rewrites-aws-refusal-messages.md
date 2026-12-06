Issue-Source: trace-sweep-divergence
Issue-Trace: wisdom-import-job-error-paths
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wisdom-import-job-error-paths wisdom-import-job-lifecycle
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom|GetImportJob|4xx->4xx|$.message
Issue-Key: wisdom|StartImportJob|4xx->4xx|$.message
Issue-Commit: 339525fde50f5f62094ff122ef6e6652afa692c4

# wisdom import-job plane rewrites AWS refusal messages for GetImportJob and StartImportJob

> _Note: this issue was identified against the code base at commit `339525fde50f5f62094ff122ef6e6652afa692c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetImportJob

## Description
Two net-new causes, both in the Wisdom (service token `wisdom`) import-job plane, and both the same defect class: the emulator refuses a request AWS also refuses, and it reaches AWS's HTTP status and error shape, but the message literal it serves is a reworded/re-cased rewrite of AWS's sentence rather than AWS's sentence. Neither cause is reported as owned by any open issue (both clusters came back with owned_by: [] and stub_path: "", i.e. the operations are implemented).

Related open issues that do NOT cover either cause below, and that the fix must not regress: 20261204T215307Z-wisdom-refusal-messages-diverge-from-aws-for-createcontent.md (its Cause 1 is the CreateContent uploadId literal, replay key wisdom|CreateContent|4xx->4xx|$.message) and 20261205T053727Z-wisdom-content-plane-serves-the-invalid-upload-pointer.md (the same literal on CreateContent and UpdateContent, filed from the behavioral corpus). Both are about the CONTENT plane; neither names StartImportJob or GetImportJob, which are separate, independently reachable call sites on the import-job plane. If the invalid-upload-pointer text lives in one shared validator, correcting that one literal may close Cause 2 together with those issues — but Cause 2 must still be re-replayed on its own fixture step, and Cause 1 is an entirely different sentence with a different error class.

Cause 1 of 2 - GetImportJob reports a missing import job with the wrong not-found sentence.
AWS: Smithy (com.amazonaws.wisdom#WisdomService, services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json) GetImportJob GET /knowledgeBases/{knowledgeBaseId}/importJobs/{importJobId}; both labels @required (importJobId -> Uuid, knowledgeBaseId -> UuidOrArn); modeled errors AccessDeniedException(403), ResourceNotFoundException(404) ('The specified resource does not exist.'), ValidationException(400). The model does not state the refusal text for a well-formed importJobId that names no import job, so: recorded behavior only - the recording shows AWS answering HTTP 404 with body message "Import job does not exist". For this error class that sentence is entirely FIXED text: it is a human-readable noun phrase for the resource type ('Import job', two words, sentence case) followed by 'does not exist', with NO trailing period and with no request value interpolated - the requested importJobId, knowledgeBaseId and account/region do not appear in it.
Emulator: HTTP 404 (status correct, error shape correct) with body message "ImportJob does not exist." - the resource noun is collapsed into the model's CamelCase shape-name spelling ('ImportJob') instead of AWS's two-word prose form, and a trailing period is appended that AWS does not emit.
Why: ResourceNotFoundException carries no sub-code that distinguishes 'no such import job' from 'no such knowledge base', so for this error class the message is the only distinguishing signal. A client that branches on, asserts on, logs or surfaces the refusal text (SDK error-mapping helpers and test suites routinely match the exact message) does not recognise the missing-import-job condition and reports it to the operator as an unknown 404; polling loops that wait for an import job to become visible and key the 'not yet there' case on AWS's sentence never fire.
Fix: the import-job lookup/refusal path of the wisdom GetImportJob handler - the not-found literal it raises must be AWS's text 'Import job does not exist' (no trailing period), not a shape-name-derived variant. Audit the neighbouring import-job refusal literals for the same shape-name-for-prose substitution.
Traces: wisdom-import-job-error-paths#task#2.

Cause 2 of 2 - StartImportJob re-cases the invalid-uploadId refusal message.
AWS: Smithy (same model) StartImportJob POST /knowledgeBases/{knowledgeBaseId}/importJobs; member `uploadId` -> UploadId, @required, @length{min:1,max:1200} (the pointer minted by StartContentUpload); importJobType -> ImportJobType @required; modeled errors AccessDeniedException(403), ConflictException(409), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ValidationException(400) ('The input fails to satisfy the constraints specified by a service.'). The model does not state the refusal text for an uploadId that is not a live upload pointer, so: recorded behavior only - the recording shows AWS answering HTTP 400 with body message "Invalid uploadId". That sentence is 100% FIXED text for this error class: the supplied uploadId value is NOT interpolated into it, and the only token that could look variable is the member name, which must be spelled exactly as the model spells the member, lowerCamelCase `uploadId`.
Emulator: HTTP 400 (status correct, error shape correct) with body message "Invalid Upload Id" - the same sentence title-cased with the member name split into three words.
Why: ValidationException carries no sub-code either, so the message is again the only signal. A caller starting an import cannot distinguish 'the upload pointer is not live, call StartContentUpload again' from any other input validation failure, so refresh/retry logic keyed on AWS's sentence does not fire and the failure surfaces as an unknown validation error.
Fix: the uploadId validation on the wisdom StartImportJob handler. If it shares the upload-pointer validator with CreateContent/UpdateContent, correct the single literal there so every call site emits AWS's text; otherwise correct this handler's own literal.
Traces: wisdom-import-job-lifecycle#task#3.

Both causes must be closed before submitting; see Steps to Reproduce for the two fixture steps to re-replay.

## Evidence
Replay of wire trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ("/__admin/health answered 200 and the :41453 data listener accepts"), bootstrap_signal false, 18 fixtures replayed, 128 steps, 119 passed, 9 mismatched, 0 errored, 0 blocked, score 93.0%, 4 divergence clusters. Two of the four clusters are owned by open issues (CreateAssistant topicIntegrationArn -> 20261130T224134Z..., CreateContent uploadId -> 20261204T215307Z...) and are NOT part of this issue. The two below are the unowned remainder.

Cause 1 - fixture wisdom-import-job-error-paths, step task#2, service wisdom, operation GetImportJob, verdict mismatch, expected_status 404 / actual_status 404.
  detail: $.message: value_mismatch (expected 'Import job does not exist', got 'ImportJob does not exist.')
  divergence_key: service=wisdom|GetImportJob|status=404->404|keys=$.message
  affected: [wisdom-import-job-error-paths#task#2] (affected_count 1)
  owned_by: [] (no open issue carries its replay key); stub_path: "" (operation is implemented)
  Required message: fixed text 'Import job does not exist' - no variable parts, no trailing period. Emulator's divergence is the resource noun spelling ('ImportJob' vs 'Import job') plus an added '.'.

Cause 2 - fixture wisdom-import-job-lifecycle, step task#3, service wisdom, operation StartImportJob, verdict mismatch, expected_status 400 / actual_status 400.
  detail: $.message: value_mismatch (expected 'Invalid uploadId', got 'Invalid Upload Id')
  divergence_key: service=wisdom|StartImportJob|status=400->400|keys=$.message
  affected: [wisdom-import-job-lifecycle#task#3] (affected_count 1)
  owned_by: [] (no open issue carries its replay key); stub_path: "" (operation is implemented)
  Required message: fixed text 'Invalid uploadId' - no request value interpolated; member name spelled lowerCamelCase as the model spells it. Emulator's divergence is purely casing/word-splitting of that fixed text.

Model evidence (smithy_query on services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json):
  GetImportJob GET /knowledgeBases/{knowledgeBaseId}/importJobs/{importJobId}; importJobId -> Uuid @required @pattern(uuid), knowledgeBaseId -> UuidOrArn @required; errors ResourceNotFoundException httpError 404, ValidationException httpError 400, AccessDeniedException httpError 403.
  StartImportJob POST /knowledgeBases/{knowledgeBaseId}/importJobs; uploadId -> UploadId @required @length{min:1,max:1200}; importJobType -> ImportJobType @required; errors include ValidationException httpError 400 and ResourceNotFoundException httpError 404.
  ResourceNotFoundException: client error, httpError 404, doc 'The specified resource does not exist.', members {message, resourceName}.
  ValidationException: client error, httpError 400, doc 'The input fails to satisfy the constraints specified by a service.'
  Neither refusal sentence is stated in the model; both are taken from the recorded responses.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus() against the emulator built from this checkout.
2. Cause 1: fixture wisdom-import-job-error-paths, step task#2 - GET /knowledgeBases/{knowledgeBaseId}/importJobs/{importJobId} with a well-formed importJobId that names no import job in an existing knowledge base. Observe HTTP 404 with body message 'ImportJob does not exist.'; AWS answers HTTP 404 ResourceNotFoundException with message 'Import job does not exist' (no trailing period).
3. Cause 2: fixture wisdom-import-job-lifecycle, step task#3 - POST /knowledgeBases/{knowledgeBaseId}/importJobs with importJobType set and an uploadId that no StartContentUpload ever minted (or that is no longer live). Observe HTTP 400 with body message 'Invalid Upload Id'; AWS answers HTTP 400 ValidationException with message 'Invalid uploadId'.
4. Both causes must be closed before submitting: re-replay wisdom-import-job-error-paths#task#2 AND wisdom-import-job-lifecycle#task#3 and confirm each reports AWS's status, error shape and the exact AWS message text.
