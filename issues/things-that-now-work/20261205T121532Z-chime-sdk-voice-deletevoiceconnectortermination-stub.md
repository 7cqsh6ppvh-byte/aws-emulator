Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-voice.termination-credentials-list-follows-put-and-delete
Issue-Shape-Id: com.amazonaws.chimesdkvoice#ChimeSDKTelephonyService
Issue-Key: chime-sdk-voice|DeleteVoiceConnectorTermination|NotImplemented
Issue-Commit: 0afab37b3305ac228de7541d98ec2d8d06084f33

# Implement chime-sdk-voice DeleteVoiceConnectorTermination: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `0afab37b3305ac228de7541d98ec2d8d06084f33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteVoiceConnectorTermination

## Description
`DeleteVoiceConnectorTermination` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/ops/delete_voice_connector_termination.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `DeleteVoiceConnectorTermination` call, so each one unblocks only when `DeleteVoiceConnectorTermination` works: `chime-sdk-voice.termination-credentials-list-follows-put-and-delete`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/ops/delete_voice_connector_termination.rs`. Replaying the corpus, the emulator refused the `DeleteVoiceConnectorTermination` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the DeleteVoiceConnectorTermination operation: operation DeleteVoiceConnectorTermination is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the chime-sdk-voice emulator
Call DeleteVoiceConnectorTermination and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
