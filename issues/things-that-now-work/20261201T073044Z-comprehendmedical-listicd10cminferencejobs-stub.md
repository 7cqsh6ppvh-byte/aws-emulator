Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: comprehendmedical.start-icd10cm-job-empty-input-prefix-rejected
Issue-Shape-Id: com.amazonaws.comprehendmedical#ComprehendMedical_20181030
Issue-Key: comprehendmedical|ListICD10CMInferenceJobs|NotImplemented
Issue-Commit: 96e214def787cf9b6e10628ce22fc78d471a9795

# Implement comprehendmedical ListICD10CMInferenceJobs: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `96e214def787cf9b6e10628ce22fc78d471a9795`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListICD10CMInferenceJobs

## Description
`ListICD10CMInferenceJobs` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/list_icd10_cm_inference_jobs.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `ListICD10CMInferenceJobs` call, so each one unblocks only when `ListICD10CMInferenceJobs` works: `comprehendmedical.start-icd10cm-job-empty-input-prefix-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/list_icd10_cm_inference_jobs.rs`. Replaying the corpus, the emulator refused the `ListICD10CMInferenceJobs` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListICD10CMInferenceJobs operation: operation ListICD10CMInferenceJobs is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the comprehendmedical emulator
Call ListICD10CMInferenceJobs and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
