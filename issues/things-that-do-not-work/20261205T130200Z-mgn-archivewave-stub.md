Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn.archive-wave-with-active-application-rejected
Issue-Shape-Id: com.amazonaws.mgn#ApplicationMigrationService
Issue-Key: mgn.archive-wave-with-active-application-rejected|run#11|AssertionError|assert code == "ConflictException", f"archiving a wave with an active application answered {code!r}: {message!r}"
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# Implement mgn ArchiveWave: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ArchiveWave

## Description
`ArchiveWave` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/archive_wave.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `ArchiveWave` call, so each one unblocks only when `ArchiveWave` works: `mgn.archive-wave-with-active-application-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/archive_wave.rs`. Replaying the corpus, the emulator refused the `ArchiveWave` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_mgn_archive_wave_with_active_application_rejected.py", line 81, in run
    assert code == "ConflictException", f"archiving a wave with an active application answered {code!r}: {message!r}"
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: archiving a wave with an active application answered 'NotImplemented': 'operation ArchiveWave is scaffolded but not implemented in this emulator'

## Steps to Reproduce
Boot the mgn emulator
Call ArchiveWave and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
