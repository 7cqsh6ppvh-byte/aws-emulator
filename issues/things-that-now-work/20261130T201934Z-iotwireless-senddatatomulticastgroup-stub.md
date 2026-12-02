Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotwireless.send-data-to-multicast-group-without-session-rejected
Issue-Shape-Id: com.amazonaws.iotwireless#iotwireless
Issue-Key: iotwireless.send-data-to-multicast-group-without-session-rejected|run#15|AssertionError|assert got == (
Issue-Commit: 8efd87494c744b93e318539076aa965f8b7c623a

# Implement iotwireless SendDataToMulticastGroup: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `8efd87494c744b93e318539076aa965f8b7c623a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendDataToMulticastGroup

## Description
`SendDataToMulticastGroup` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-iotwireless-iotwireless/src/ops/send_data_to_multicast_group.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `SendDataToMulticastGroup` call, so each one unblocks only when `SendDataToMulticastGroup` works: `iotwireless.send-data-to-multicast-group-without-session-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-iotwireless-iotwireless/src/ops/send_data_to_multicast_group.rs`. Replaying the corpus, the emulator refused the `SendDataToMulticastGroup` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_iotwireless_send_data_to_multicast_group_without_session_rejected.py", line 194, in run
    assert got == (
           ^^^^^^^^
AssertionError: a multicast send without a started session should be refused on state, got ('NotImplemented', 'operation SendDataToMulticastGroup is scaffolded but not implemented in this emulator')

## Steps to Reproduce
Boot the iotwireless emulator
Call SendDataToMulticastGroup and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
