Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: qconnect.start-import-job-missing-required-headers-rejected
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: qconnect.start-import-job-missing-required-headers-rejected|run#14|AssertionError|assert got == expected, f"an import file without the required columns answered {got!r}, expected {expected!r}"
Issue-Commit: c24d5617eedc154e3456e4cb89c9f07d59e94c4b

# Implement qconnect StartImportJob: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `c24d5617eedc154e3456e4cb89c9f07d59e94c4b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartImportJob

## Description
`StartImportJob` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-qconnect-wisdomservice/src/ops/start_import_job.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `StartImportJob` call, so each one unblocks only when `StartImportJob` works: `qconnect.start-import-job-missing-required-headers-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-qconnect-wisdomservice/src/ops/start_import_job.rs`. Replaying the corpus, the emulator refused the `StartImportJob` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_qconnect_start_import_job_missing_required_headers_rejected.py", line 90, in run
    assert got == expected, f"an import file without the required columns answered {got!r}, expected {expected!r}"
           ^^^^^^^^^^^^^^^
AssertionError: an import file without the required columns answered ('NotImplemented', 'operation StartImportJob is scaffolded but not implemented in this emulator'), expected ('ValidationException', 'One or more required headers [Name, Routing Profile(s), Channel, Content] are missing from received headers [Name, Content, Description]')

## Steps to Reproduce
Boot the qconnect emulator
Call StartImportJob and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
