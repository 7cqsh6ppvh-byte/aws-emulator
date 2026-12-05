Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__cloudformation.deploy-prepared-statement-cloudformation-round-trip
Issue-Key: athena|GetPreparedStatement|ResourceNotFoundException
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# athena GetPreparedStatement: an unknown WorkGroup is refused as ResourceNotFoundException instead of InvalidRequestException

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPreparedStatement

## Description
One cause.

Cause 1 of 1: GetPreparedStatement misclassifies the "workgroup does not exist" refusal.
Failing check: athena__cloudformation.deploy-prepared-statement-cloudformation-round-trip

AWS: Athena refuses GetPreparedStatement for a workgroup the account does not hold with HTTP 400 `InvalidRequestException` and the message `WorkGroup is not found.` — fixed text, no variable parts (the workgroup name is not interpolated into it). Smithy (services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json): GetPreparedStatement models InvalidRequestException (client, HTTP 400), ResourceNotFoundException (client, HTTP 400) and InternalServerException (server, HTTP 500); the model documents ResourceNotFoundException only as "A resource, such as a workgroup, was not found" and does not state which of the two carries a missing workgroup, so the recorded behavior is the requirement here: the recording shows the missing-workgroup refusal arriving as InvalidRequestException with that message. (The statement-missing-inside-an-existing-workgroup case is NOT exercised by this check and no claim is made about it.)

Emulator: the same call is refused with `ResourceNotFoundException` and the message `WorkGroup is not found.` — the status and the message text match, only the error code diverges. Replay output: `AssertionError: expected ('InvalidRequestException', 'WorkGroup is not found.'), got ('ResourceNotFoundException', 'WorkGroup is not found.')`.

Why: a client that distinguishes Athena's two 400 classes gets the wrong one. botocore/SDK exception types are generated per shape, so `except athena.exceptions.InvalidRequestException` (and any retry/branching keyed on `Error.Code == "InvalidRequestException"`) never fires; code that treats ResourceNotFoundException as a distinct, differently-handled condition (e.g. re-creating a resource vs. reporting a bad request) takes the wrong branch. Here it surfaces at the end of a CloudFormation round trip: after the stack that owned the workgroup is deleted, the post-delete probe that must see InvalidRequestException sees ResourceNotFoundException and the whole deploy check fails.

Fix: the GetPreparedStatement handler's refusal classification — the `not_found()` helper that builds every miss in that operation's handler currently returns ResourceNotFoundException for both the unknown-workgroup and unknown-statement paths; the unknown-workgroup path must raise InvalidRequestException with the unchanged message. Belongs in the operation's handler, not in state or serialization (state already answers "this account does not hold the workgroup" correctly, and the message it carries is already right).

Traces: athena__cloudformation.deploy-prepared-statement-cloudformation-round-trip (the check deploys an AWS::Athena::WorkGroup + AWS::Athena::PreparedStatement stack, reads the statement back through Athena, updates the stack to drop the statement, deletes the stack, then asserts the post-delete GetPreparedStatement refusal). Handler cited above: services/service-com-amazonaws-athena-amazonathena/src/ops/get_prepared_statement.rs lines 163-168 (the workgroup check) and 192-200 (`fn not_found`).

## Evidence
Expected (recorded AWS): GetPreparedStatement(StatementName=<name>, WorkGroup=<deleted workgroup>) -> HTTP 400, Error.Code = "InvalidRequestException", Error.Message = "WorkGroup is not found."

Actual (emulator): HTTP 400, Error.Code = "ResourceNotFoundException", Error.Message = "WorkGroup is not found."

Replay assertion:
  File "check_athena__cloudformation_deploy_prepared_statement_cloudformation_round_trip.py", line 232, in run / line 137, in expect_error
  AssertionError: expected ('InvalidRequestException', 'WorkGroup is not found.'), got ('ResourceNotFoundException', 'WorkGroup is not found.')

Message parts: "WorkGroup is not found." is entirely fixed text for this error class — it contains no request- or state-derived value, and the emulator already reproduces it exactly. The divergence is confined to the error code (and therefore to the SDK exception shape the client sees).

Source of the emulator's choice: services/service-com-amazonaws-athena-amazonathena/src/ops/get_prepared_statement.rs, `if !store.holds_work_group(&input.work_group) { return Err(not_found(crate::state::WORK_GROUP_NOT_FOUND)); }` where `not_found` constructs `ResourceNotFoundException`.

## Steps to Reproduce
1. Create an Athena workgroup (directly, or via a CloudFormation stack with AWS::Athena::WorkGroup + AWS::Athena::PreparedStatement as the check does).
2. Delete the workgroup (or delete the stack that owns it), so the account no longer holds it.
3. Call athena GetPreparedStatement(StatementName=<any name matching ^[a-zA-Z_][a-zA-Z0-9_@:]{1,256}$>, WorkGroup=<the now-absent workgroup>).
4. Observe the refusal's Error.Code: AWS answers InvalidRequestException with message "WorkGroup is not found."; the emulator answers ResourceNotFoundException with the same message.

Or replay the single behavioral check: athena__cloudformation.deploy-prepared-statement-cloudformation-round-trip.
