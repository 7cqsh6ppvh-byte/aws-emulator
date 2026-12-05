Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue.connection-type-unknown-name-rejected
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue.connection-type-unknown-name-rejected|run#5|AssertionError|assert message == "The connection type is not available.", (
Issue-Commit: c9ef1d624cb56ec410e1e96f51aa7d05ee57e6e9

# glue DescribeConnectionType unknown-type refusal message is still emulator-authored (reopens the flipped message fix)

> _Note: this issue was identified against the code base at commit `c9ef1d624cb56ec410e1e96f51aa7d05ee57e6e9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConnectionType

## Description
REOPENS 20261128T224517Z-glue-describeconnectiontype-absent-type-refusal-message-is-emulator.md: its fix left the call refused.

That issue was closed by changing the DescribeConnectionType not-found message constant, but the refusal this behavioral check replays is still refused with a message that is not the one AWS serves — the constant was moved to the OTHER wording, so the divergence survived the fix with its two strings swapped. One cause.

Cause 1 of 1: DescribeConnectionType on a connection-type name that is not in the account's connection-type catalog is refused with the right status and the right error class but the wrong message text.
AWS: Smithy (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json) models DescribeConnectionTypeRequest.ConnectionType -> NameString, @required, @length 1..255, and binds the errors AccessDeniedException, InvalidInputException, ValidationException and InternalServiceException; the model documents no message text, so the message is recorded behavior only. The recording replayed by this check shows AWS refusing a ConnectionType token nobody registered with HTTP 400, Error.Code InvalidInputException and Error.Message exactly 'The connection type is not available.' That whole sentence is FIXED text for this error class: it interpolates no part of the request (it does not echo the ConnectionType looked up) and no state value, and it ends in a period. The same recording shows the sibling refusals of DeleteConnectionType as EntityNotFoundException with the message template 'Connection type <ConnectionType> does not exist' — fixed text 'Connection type ' / ' does not exist' around the ConnectionType value taken from the request, no trailing period — for both an unregistered name and a built-in connector type (the recording uses the built-in ADOBEANALYTICS); the check never reached those asserts because it stopped on the Describe message, so they are reported here as the surrounding requirement, not as observed divergences.
Emulator: the same call is refused HTTP 400 with Error.Code InvalidInputException (correct) and Error.Message 'The connection type does not exist.' — different fixed text ('does not exist' where AWS says 'is not available'). This is the exact wording the closed issue above asked for, so the two sentences were exchanged rather than corrected: AWS words the Describe miss as unavailability and words only the Delete miss as non-existence.
Why: the message is the only part of this refusal that says WHY the type could not be described, and its text is a requirement of the error class. A client, CLI user or test that matches AWS's 'The connection type is not available.' to tell an unusable connection type apart from a name that was never registered sees a sentence no AWS Region produces, and any exact-match assertion on AWS's wording fails. It also means the two refusal classes of this surface (Describe vs Delete) can no longer be distinguished by their text the way AWS distinguishes them.
Fix: the not-found/unavailable message constant on the catalog-lookup refusal path of the DescribeConnectionType handler in the glue service crate — and, since the previous fix swapped the pair, it must be corrected WITHOUT changing the DeleteConnectionType 'Connection type <name> does not exist' template, which is a separate constant in a separate handler.
Traces: behavioral check glue.connection-type-unknown-name-rejected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 673/720 passed.

### glue — [mismatch] glue.connection-type-unknown-name-rejected
  check_glue_connection_type_unknown_name_rejected.py line 34:
    assert message == "The connection type is not available."
  AssertionError: unexpected message for an unknown connection type: 'The connection type does not exist.'

The check calls glue.describe_connection_type(ConnectionType=<unique name nobody registered>) and reads (Error.Code, Error.Message) off the ClientError. Error.Code is InvalidInputException as expected and the HTTP status is 400 as expected; the single diverging field is Error.Message: expected 'The connection type is not available.', got 'The connection type does not exist.'. Both strings are entirely fixed text — no request value, generated id, timestamp or other per-run value appears in either — so the divergence is wholly in the wording the emulator serves.

The closed issue 20261128T224517Z-glue-describeconnectiontype-absent-type-refusal-message-is-emulator.md asserted the opposite pairing (expected 'does not exist', got 'is not available') from a wire fixture step; after that fix the emulator serves 'does not exist' and this behavioral recording of the unregistered-name path still diverges.

## Steps to Reproduce
1. Clone this checkout and boot the emulator from it.
2. POST AWSGlue.DescribeConnectionType with {"ConnectionType": "sim2real-behav-conntype-missing-<anything>"} — any token no connection type in the account provides.
3. Observe HTTP 400 with Error.Code InvalidInputException and read Error.Message: the emulator serves 'The connection type does not exist.' where AWS serves 'The connection type is not available.'.
4. Positive control in the same check: DescribeConnectionType on the built-in connector type ADOBEANALYTICS must still succeed and echo ConnectionType=ADOBEANALYTICS.
5. Then DeleteConnectionType on that same missing token, and on ADOBEANALYTICS: both must be refused EntityNotFoundException with 'Connection type <ConnectionType> does not exist' (no trailing period) — do not change these while fixing step 3.
6. Re-replay behavioral check glue.connection-type-unknown-name-rejected.
