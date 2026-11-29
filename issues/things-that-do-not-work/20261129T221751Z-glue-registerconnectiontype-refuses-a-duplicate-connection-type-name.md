Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue.connection-type-registration-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue.connection-type-registration-lifecycle|run#17|AssertionError|assert code == "AlreadyExistsException", f"re-registering an existing connection type name gave {code!r}"
Issue-Commit: f104537a1aab27d6beff8f7f179845ff627d34ba

# glue RegisterConnectionType refuses a duplicate connection-type name with InvalidInputException "Connection type already exists." instead of AlreadyExistsException "Connection type already exists: <ConnectionType>"

> _Note: this issue was identified against the code base at commit `f104537a1aab27d6beff8f7f179845ff627d34ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterConnectionType

## Description
Cause 1 of 1: the duplicate-registration refusal of RegisterConnectionType is classified and worded as an invalid-input rejection instead of an already-exists conflict. Failing check: glue.connection-type-registration-lifecycle.

AWS: recorded behavior only for the error class — a RegisterConnectionType call whose `ConnectionType` names a custom connection type this account has ALREADY registered is refused HTTP 400 with `Error.Code` = `AlreadyExistsException` and `Error.Message` = "Connection type already exists: <ConnectionType>". The fixed text of that message is "Connection type already exists: "; its one variable part is the `ConnectionType` value taken verbatim from the request (the check builds a fresh REST-prefixed name per run, so no literal name is part of the requirement). Smithy (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json): `com.amazonaws.glue#AlreadyExistsException` is a modeled client error of this service, httpError 400, documented "A resource to be created or added already exists."; the model's error list for RegisterConnectionType enumerates only AccessDeniedException, InternalServiceException, InvalidInputException, OperationTimeoutException, ResourceNumberLimitExceededException and ValidationException, so the recorded refusal is what pins the code here, not the operation's error list.

Emulator: the first registration, DescribeConnectionType and ListConnectionTypes all behave; the second, identical RegisterConnectionType is refused with `InvalidInputException` and the fixed sentence "Connection type already exists." (no connection-type name, trailing period). Replay output: `AssertionError: re-registering an existing connection type name gave 'InvalidInputException'`. The handler decides this branch on the registered-name lookup and deliberately picks InvalidInputException, and the sentence is a name-free constant (its own doc comment records the choice as unpinned).

Why: a client cannot tell a benign "this connector is already registered" conflict from a malformed request. botocore/SDK error handling that matches on `AlreadyExistsException` (the idiomatic create-if-absent / ignore-conflict path, and what SDK retry and CloudFormation-style converge logic keys on) never fires, so a re-registration is surfaced to the caller as a bad-input failure; code matching on InvalidInputException for genuine shape problems is also polluted. The message additionally withholds the connection-type name AWS echoes, so a caller holding several registrations cannot tell which name collided.

Fix: the duplicate-name branch of the RegisterConnectionType handler and its message — the operation's error channel needs the already-exists classification, and the refusal sentence needs the request's ConnectionType interpolated. Note: the handler was delivered by the resolved issue 20261117T183344Z-glue-registerconnectiontype-stub.md (the operation itself works; only this refusal class diverges), so this is a net-new fidelity defect, not a reopen of that stub issue. Open issues on neighbouring connection-type reads (e.g. 20261121T221844Z / 20261123T140534Z, both fixed) do not cover this refusal.

Traces: glue.connection-type-registration-lifecycle (the negative leg after the register/describe/list legs pass).

## Evidence
Check glue.connection-type-registration-lifecycle, second RegisterConnectionType with the same ConnectionType (IntegrationType=REST, same ConnectionProperties/ConnectorAuthenticationConfiguration/RestConfiguration):

Expected (recorded AWS): HTTP 400, Error.Code = "AlreadyExistsException", Error.Message = "Connection type already exists: <ConnectionType>" — fixed text "Connection type already exists: " + the ConnectionType sent in the request.

Actual (emulator): HTTP 400, Error.Code = "InvalidInputException", Error.Message = "Connection type already exists." — fixed constant, no ConnectionType interpolated.

Replay failure: `assert code == "AlreadyExistsException"` -> `AssertionError: re-registering an existing connection type name gave 'InvalidInputException'` (check_glue_connection_type_registration_lifecycle.py line 106). The follow-on assertion on the message (`msg == f"Connection type already exists: {connection_type_name}"`) is also unmet.

Handler source: services/service-com-amazonaws-glue-awsglue/src/ops/register_connection_type.rs lines 224-237 returns RegisterConnectionTypeErrorModeled::InvalidInputException with crate::state::messages::CONNECTION_TYPE_ALREADY_EXISTS, defined at services/service-com-amazonaws-glue-awsglue/src/state/messages.rs line 1665 as "Connection type already exists.".

## Steps to Reproduce
1. glue.register_connection_type(ConnectionType="REST-<unique-name>", IntegrationType="REST", Description="...", ConnectionProperties={"Url": {...}}, ConnectorAuthenticationConfiguration={"AuthenticationTypes": ["BASIC"], "BasicAuthenticationProperties": {...}}, RestConfiguration={}) — succeeds.
2. Call glue.register_connection_type again with the SAME ConnectionType value.
3. Observe the refusal: the emulator answers InvalidInputException / "Connection type already exists."; AWS answers AlreadyExistsException / "Connection type already exists: REST-<unique-name>".
4. Replay check glue.connection-type-registration-lifecycle to confirm.
