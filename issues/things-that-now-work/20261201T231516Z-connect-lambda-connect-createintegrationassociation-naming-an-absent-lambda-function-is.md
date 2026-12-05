Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connect__lambda.message-processor-association-to-an-absent-function-rejected
Issue-Key: connect__lambda.message-processor-association-to-an-absent-function-rejected|run#13|AssertionError|assert got == expected, f"association to an absent function: got {got!r}, expected {expected!r}"
Issue-Commit: a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06

# connect: CreateIntegrationAssociation naming an absent Lambda function is refused with the generic 'Resource not found' instead of AWS's 'Specified resource not found'

> _Note: this issue was identified against the code base at commit `a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateIntegrationAssociation

## Description
1 cause.

Cause 1 of 1: the ResourceNotFoundException message text for a MESSAGE_PROCESSOR integration association whose IntegrationArn names a Lambda function that does not exist.
  AWS:      Smithy: connect CreateIntegrationAssociation (PUT /instance/{InstanceId}/integration-associations) models ResourceNotFoundException, errorKind client, httpError 404. Recorded behavior for the message: AWS answers 404 ResourceNotFoundException with the message `Specified resource not found` — that text is entirely fixed, it carries no value from the request or from state.
  Emulator: the status (404) and the error code (ResourceNotFoundException) are right, but the message is `Resource not found`.
  Why:      A client (or a CLI user) matching on the refusal text, or an SDK test asserting the documented message, sees a message AWS never emits; the two differ in wording, not just whitespace. The same generic 'Resource not found' text is already reported for this service's storage-config operations in the open issue 20261201T215214Z-connect-logs-s3-connect-updateinstancestorageconfig-disassociateinstancestorageconfig-refuse-an-unknown-associationid-with.md; that issue is about UpdateInstanceStorageConfig/DisassociateInstanceStorageConfig and an unknown AssociationId and does not cover CreateIntegrationAssociation's absent-IntegrationArn path, so this is filed separately and may share a fix with it.
  Fix:      The CreateIntegrationAssociation handler's not-found refusal in the connect service (the message it attaches to ResourceNotFoundException when the IntegrationArn's target does not resolve). The rest of the contract the check exercises is already correct: the refused request records no association, and the identical request is accepted once the function exists.
  Traces:   connect__lambda.message-processor-association-to-an-absent-function-rejected.

## Evidence
Expected: ('ResourceNotFoundException', 'Specified resource not found'). Actual: ('ResourceNotFoundException', 'Resource not found').
AssertionError: association to an absent function: got ('ResourceNotFoundException', 'Resource not found'), expected ('ResourceNotFoundException', 'Specified resource not found')
HTTP status and error code are correct (404 / ResourceNotFoundException); only the message text diverges. The message has no variable parts — the whole sentence is fixed text.

## Steps to Reproduce
1. CreateInstance (IdentityManagementType CONNECT_MANAGED) and wait for InstanceStatus ACTIVE.
2. Call CreateIntegrationAssociation with InstanceId=<that instance>, IntegrationType=MESSAGE_PROCESSOR and IntegrationArn=arn:aws:lambda:<region>:<account>:function:<a name no function holds>.
3. Inspect the refusal: code is ResourceNotFoundException but the message is 'Resource not found' where AWS says 'Specified resource not found'.
4. Replay the behavioral check connect__lambda.message-processor-association-to-an-absent-function-rejected.
