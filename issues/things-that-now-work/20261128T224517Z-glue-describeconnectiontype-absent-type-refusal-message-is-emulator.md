Issue-Source: trace-sweep-divergence
Issue-Trace: glue-connection-type-registration-lifecycle
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-connection-type-registration-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|DescribeConnectionType|4xx->4xx|$.Message
Issue-Commit: 1d3b8cc96ddf3537e7b93e5ce56c756381f6ed90

# Glue DescribeConnectionType absent-type refusal message is emulator-authored

> _Note: this issue was identified against the code base at commit `1d3b8cc96ddf3537e7b93e5ce56c756381f6ed90`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConnectionType

## Description
One net-new root cause in glue: DescribeConnectionType refuses a connection type that is not present with the right HTTP status and the right error class, but with a message the emulator wrote itself instead of the sentence AWS emits for that error class.

Cause 1 of 1: DescribeConnectionType's absent-connection-type refusal says 'The connection type is not available.' instead of AWS's 'The connection type does not exist.'
AWS: DescribeConnectionType.ConnectionType is @required (Smithy: DescribeConnectionTypeRequest.ConnectionType -> NameString, required, @length min 1 max 255; operation models AccessDeniedException, InvalidInputException, ValidationException, InternalServiceException). When the named connection type is not present in the account's connection-type catalog — e.g. a custom REST- type that was never registered or has been deregistered — the call is refused HTTP 400 with the message 'The connection type does not exist.' (recorded behavior only: the model documents no message text, and the recording is the authority for the sentence). The whole message is FIXED text: it interpolates no part of the request and no state value — it does not echo the ConnectionType that was looked up — and it ends in a period. The error class and HTTP status the emulator already sends are correct; only the sentence diverges.
Emulator: the same refusal carries HTTP 400 and the same error class, but the message 'The connection type is not available.' — different fixed text ('is not available' in place of 'does not exist'), which states unavailability (a transient/entitlement condition) where AWS states non-existence.
Why: the message is the only part of this refusal that says WHY the type could not be described, and its text is a requirement of the error class. A client (or a test, or a CLI user) that matches AWS's 'does not exist' sentence to distinguish a never-registered/deregistered connection type from a type that exists but is not usable in this account sees text no AWS region produces, and an exact-match assertion on AWS's wording fails. It also makes the deregistration half of a register/describe/deregister lifecycle unverifiable against AWS's own wording.
Fix: the not-found message constant in the DescribeConnectionType handler of the glue service crate (the connection-type catalog lookup's refusal path) — the same defect class as the RegisterConnectionType message in this fixture, which is a separate constant in a separate handler.
Traces: glue-connection-type-registration-lifecycle#task#5.

Related but NOT covering: the open issue 20261127T140236Z-glue-not-found-and-invalid-input-refusal-messages.md records this same defect class on other glue operations and includes step task#3 (RegisterConnectionType) of this very fixture, but it carries no replay key for task#5 and names no DescribeConnectionType message, so this divergence is unowned. 20261127T055032Z-glue-synthesized-read-documents-diverge-from-aws-getplan.md covers the SUCCESSFUL DescribeConnectionType catalog document (200 bodies), not this 400 refusal.

## Evidence
Fixture glue-connection-type-registration-lifecycle, step task#5 (DescribeConnectionType on a connection type that is not present), expected 400 / actual 400 — status and error class agree, one key diverges:
  $.Message: value_mismatch (expected 'The connection type does not exist.', got 'The connection type is not available.')

Both strings are entirely fixed text — neither contains a request value, a generated id, a timestamp or any per-run value — so the divergence is wholly in the wording the emulator serves. Cluster affected_count 1 (this step only).

## Steps to Reproduce
1. Pick a ConnectionType token that no connection type in the account provides (for example a custom 'REST-<SOMETHING>' type that was never registered, or one that was registered and then deregistered).
2. POST AWSGlue.DescribeConnectionType with {"ConnectionType": "<that token>"}.
3. Observe HTTP 400 and read $.Message: the emulator serves 'The connection type is not available.' where AWS serves 'The connection type does not exist.'
4. Replay fixture glue-connection-type-registration-lifecycle and inspect step task#5.
