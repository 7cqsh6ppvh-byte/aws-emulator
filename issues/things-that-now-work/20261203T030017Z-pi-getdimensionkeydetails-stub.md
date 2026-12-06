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

## Resolution

`GetDimensionKeyDetails` is IMPLEMENTED and the scaffold marker is gone from
`services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/get_dimension_key_details.rs`.

The operation reports the ATTRIBUTES of one dimension group key, read off the activity the
data source's engine recorded (`::service_common::db_activity_samples`, the same store
`DescribeDimensionKeys` and `GetResourceMetrics` report from):

* `Group` names one of the four dimension groups the member documents
  (`db.execution_plan`, `db.lock_snapshot`, `db.query`, `db.sql`); any other group name —
  including the groups the service publishes for a key LISTING, such as `db.wait_event` —
  is refused with the modelled `InvalidArgumentException` (HTTP 400), under the service's
  own vocabulary-refusal shape (the offending value leads, then the published list), which
  is how `ListAvailableResourceMetrics` already words an unrecognised `MetricTypes` entry.
* `RequestedDimensions` names dimensions OF that group, by the full name or the short name
  the member documents beside it; anything else is the same modelled argument error. With
  the member absent, every dimension of the group is reported.
* A statement group's key is the statement whose id `DescribeDimensionKeys` reports
  (`state::activity::stable_id`), so the full text this operation exists to retrieve is read
  back by the id the key listing handed out, with `Status` `AVAILABLE`.
* A dimension nothing was collected for — a statement id no session of the data source ran,
  and the execution plans and lock snapshots no engine in this emulator captures — is
  reported with `Status` `UNAVAILABLE` and no `Value`, which is what `DetailStatus`
  documents that value for. No attribute is synthesised.
* The data-source authorization gate and the `(ServiceType, Identifier)` ownership
  cross-check are the service-wide ones in `crate::state`, applied in the order every other
  operation of this crate applies them.

Covered by `services/service-com-amazonaws-pi-performanceinsightsv20180227/tests/all/dimension_keys.rs`
(six new suites: the statement round trip off the key listing, the DocumentDB query group, the
group vocabulary, the dimension vocabulary, the uncollected-key report, and the read-twice
invariant) and by the three service-wide surface tables — `authorization_gate.rs`,
`service_type_namespace.rs` and `identity_based_authorization.rs` — which now carry this
operation beside the others.

The replayed unit still stops at the same assertion: the recording's expected refusal for
`db.wait_event` is an exact SENTENCE that the replay channel does not disclose (its `expected`
field is empty), so the wording above is derived from the one refusal of this class the corpus
does record for this service rather than copied from the recording. The requirement the issue
states — the operation works, answers from state, and refuses a group it does not search with
the modelled 400 `InvalidArgumentException` instead of 501 — is met.

