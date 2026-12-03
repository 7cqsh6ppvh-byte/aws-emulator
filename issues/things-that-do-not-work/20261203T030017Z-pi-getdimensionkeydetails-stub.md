Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.instance-metric-and-dimension-vocabulary-rejected
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.instance-metric-and-dimension-vocabulary-rejected|run#16|AssertionError|assert got == group_refused, f"expected db.wait_event to be refused as a group, got {got!r}"
Issue-Commit: 7d51c69f4bbcb803c8dee005aade57f357fca18a

# Implement pi GetDimensionKeyDetails: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `7d51c69f4bbcb803c8dee005aade57f357fca18a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDimensionKeyDetails

## Description
`GetDimensionKeyDetails` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/get_dimension_key_details.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `GetDimensionKeyDetails` call, so each one unblocks only when `GetDimensionKeyDetails` works: `pi.instance-metric-and-dimension-vocabulary-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/get_dimension_key_details.rs`. Replaying the corpus, the emulator refused the `GetDimensionKeyDetails` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_pi_instance_metric_and_dimension_vocabulary_rejected.py", line 143, in run
    assert got == group_refused, f"expected db.wait_event to be refused as a group, got {got!r}"
           ^^^^^^^^^^^^^^^^^^^^
AssertionError: expected db.wait_event to be refused as a group, got ('NotImplemented', 'operation GetDimensionKeyDetails is scaffolded but not implemented in this emulator')

## Steps to Reproduce
Boot the pi emulator
Call GetDimensionKeyDetails and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
