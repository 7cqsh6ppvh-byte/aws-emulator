Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: arc-region-switch.list-plan-executions-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.arcregionswitch#ArcRegionSwitch
Issue-Key: arc-region-switch.list-plan-executions-unissued-next-token-rejected|run#12|AssertionError|assert got == ("ValidationException", f"Failed to decrypt or deserialize the token: {_FORGED}"), (
Issue-Commit: e97df056800f4bf10d7ae9c63ef6f09e500fc4bd

# ListPlanExecutions: forged/unissued nextToken rejected with a non-AWS ValidationException message

> _Note: this issue was identified against the code base at commit `e97df056800f4bf10d7ae9c63ef6f09e500fc4bd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListPlanExecutions

## Description
Cause 1 of 1: ListPlanExecutions rejects a pagination token the service never issued with the right error code but the wrong error message, so the refusal does not match AWS's wording.

AWS: ARC Region switch pagination tokens are opaque, encrypted/serialized values. Smithy (services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json): ListPlanExecutions input member `nextToken` targets `String`, operation is `@paginated(inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: items)`; the model binds only AccessDeniedException (403) and ResourceNotFoundException (404) to the operation, so ValidationException is the service-common client error used for a malformed token — the model states no message text. Recorded behavior only for the message: when `nextToken` is a value the service never issued, AWS refuses the call with error code `ValidationException` and the message `Failed to decrypt or deserialize the token: <nextToken>`. Fixed text: `Failed to decrypt or deserialize the token: ` — the only variable part is the rejected token value echoed verbatim from the request's `nextToken` member (in the recorded check that value was the forged literal the check sent). A token the service DID issue for the same plan must still be honoured and return the remaining page.

Emulator: returns error code `ValidationException` (correct) but the message `nextToken is not a pagination token this service issued: <nextToken>` — a wholly different sentence, with the token appended after a different fixed prefix. The replayed check asserted the `(code, message)` pair and got `('ValidationException', 'nextToken is not a pagination token this service issued: forged-page-token-never-issued')` where AWS produces `('ValidationException', 'Failed to decrypt or deserialize the token: forged-page-token-never-issued')`.

Why: clients and test suites that match on the refusal message (log scraping, error-classification helpers, retry/pagination wrappers that distinguish a corrupt-token failure from other validation failures, and assertions on AWS-documented wording) see a message AWS never emits. The code is right, so the failure is silent until a string match is made, at which point behaviour diverges from AWS.

Fix: the ListPlanExecutions handler's nextToken validation path for the arc-region-switch service — the branch that builds the ValidationException for an undecodable/unknown pagination token must emit AWS's message template `Failed to decrypt or deserialize the token: {nextToken}` (fixed prefix + the request's nextToken value), keeping the HTTP status and `ValidationException` code it already returns, and must not change the accept path for tokens the emulator itself issued.

Traces: arc-region-switch.list-plan-executions-unissued-next-token-rejected.

## Evidence
Failing check arc-region-switch.list-plan-executions-unissued-next-token-rejected (mismatch):

  AssertionError: expected ValidationException for a token the service never issued, got ('ValidationException', 'nextToken is not a pagination token this service issued: forged-page-token-never-issued')

Expected (AWS): ('ValidationException', 'Failed to decrypt or deserialize the token: forged-page-token-never-issued')
Actual (emulator): ('ValidationException', 'nextToken is not a pagination token this service issued: forged-page-token-never-issued')

Error code matches; the message's fixed text diverges. The rest of the check passed: the first one-item page carried a nextToken, and that issued token returned the second (last) item with no further nextToken — only the refusal message is wrong.

## Steps to Reproduce
1. Create an IAM role trusted by arc-region-switch.amazonaws.com and grant it arc-region-switch:ApprovePlanExecutionStep.
2. CreatePlan: activePassive recovery approach, two regions, executionRole = that role, with one workflow step of executionBlockType ManualApproval (executionApprovalConfig.approvalRole = that role).
3. Wait for the plan's regional resources, then StartPlanExecution twice; for each, wait for state pendingManualApproval, CancelPlanExecution, and wait for state canceled — giving the plan two terminal executions.
4. Call ListPlanExecutions(planArn=<plan>, maxResults=1) and keep the returned nextToken.
5. Call ListPlanExecutions(planArn=<plan>, maxResults=1, nextToken='forged-page-token-never-issued').
   Expected: ValidationException with message 'Failed to decrypt or deserialize the token: forged-page-token-never-issued'.
   Actual: ValidationException with message 'nextToken is not a pagination token this service issued: forged-page-token-never-issued'.
6. Re-issue the call with the token from step 4 and confirm it still returns the remaining page (it does).
