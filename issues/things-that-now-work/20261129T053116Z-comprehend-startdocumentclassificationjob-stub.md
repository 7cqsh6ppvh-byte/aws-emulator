Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: comprehend.start-document-classification-job-without-classifier-rejected
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend.start-document-classification-job-without-classifier-rejected|run#19|AssertionError|assert got == ("InvalidRequestException", _NO_MODEL_MESSAGE), (
Issue-Commit: 1c72814831f44db89d7179343f869a19df68fe6f

# Implement comprehend StartDocumentClassificationJob: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `1c72814831f44db89d7179343f869a19df68fe6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartDocumentClassificationJob

## Description
`StartDocumentClassificationJob` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-comprehend-comprehend-20171127/src/ops/start_document_classification_job.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `StartDocumentClassificationJob` call, so each one unblocks only when `StartDocumentClassificationJob` works: `comprehend.start-document-classification-job-without-classifier-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-comprehend-comprehend-20171127/src/ops/start_document_classification_job.rs`. Replaying the corpus, the emulator refused the `StartDocumentClassificationJob` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_comprehend_start_document_classification_job_without_classifier_rejected.py", line 127, in run
    assert got == ("InvalidRequestException", _NO_MODEL_MESSAGE), (
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: a job naming no classifier and no flywheel answered ('NotImplemented', 'operation StartDocumentClassificationJob is scaffolded but not implemented in this emulator'), expected ('InvalidRequestException', 'CLASSIFIER_ARN_INVALID_MESSAGE: The provided classifier ARN is invalid.')

## Steps to Reproduce
Boot the comprehend emulator
Call StartDocumentClassificationJob and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
