Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sqs__stepfunctions.lambda-start-sfn-missing-permission-negative
Issue-Key: lambda__sqs__stepfunctions.lambda-start-sfn-missing-permission-negative|run#34|AssertionError|assert confirm_payload.get("message") == expected_message, (
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# lambda__sqs__stepfunctions: the StartExecution AccessDeniedException message appends the authorization-details trailer to a Lambda execution-role implicit-deny refusal whose recording carries none

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
ONE root cause, grounded in the failing check under the `lambda__sqs__stepfunctions` heading that the replay marks neither ALREADY FILED nor OWNED by an open issue. (The other two failures under this heading ARE owned and are skipped.)

=== Cause 1 of 1: the states:StartExecution implicit-deny AccessDeniedException message is emitted with the console-URL / GetRequestAuthorizationDetails trailer, which this denial class does not carry ===

AWS: recorded behavior only — Smithy models no message text and no authorization error here. smithy_query on services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json: `StartExecution` (stateMachineArn required/Arn @length 1-256, name @length 1-80, input SensitiveData @length 0-262144, traceHeader @length 0-256) models only ExecutionAlreadyExists, ExecutionLimitExceeded, InvalidArn, InvalidExecutionInput, InvalidName, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDeleting, StateMachineDoesNotExist and ValidationException. `AccessDeniedException` is the authorization layer's service-common error and its text is recorded behavior only. For this class — a caller whose identity grants nothing for the action (implicit deny), here a Lambda function's execution-role session after the grant was revoked — the recorded Error.Message is ONE sentence and stops there. Fixed text: `User: <caller-arn> is not authorized to perform: states:StartExecution on resource: <stateMachineArn> because no identity-based policy allows the states:StartExecution action`; the variable parts are <caller-arn>, the assumed-role session ARN of the calling identity (`arn:aws:sts::<account>:assumed-role/<role-name>/<session-name>`), and <stateMachineArn>, the ARN the request named. Error.Code `AccessDeniedException` and the HTTP status the emulator serves are correct, and the revoked-grant decision itself is correct.

Emulator: the deny-reason sentence is byte-for-byte right, then a second sentence AWS did not send for this refusal is appended: `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>`. The <authorization-id> is a per-run token and is not the defect; the defect is the presence of the whole sentence, appended by the Step Functions refusal path regardless of denial class. The check's granted and restored legs pass (the identical call starts and finishes an execution), so only the refusal's wording diverges.

Why: a client relying on AWS's behavior matches, logs or asserts on the denial text, and permission-troubleshooting automation parses it. It receives text AWS never sent for this class, so message-equality assertions and diagnostics written against real AWS break even though status and code match, and an operator is pointed at an authorization id that identifies nothing. Because a sibling denial class needs the trailer PRESENT, a blanket on/off choice keeps half the corpus wrong.

Fix: the Step Functions authorization-refusal serializer — the shared `AccessDeniedException` body builder the sfn operation handlers call — must emit the trailer per denial class/recording instead of unconditionally.

Related already-filed work, none of which carries this check's replay key: the FIXED issue 20261127T173710Z-iam-stepfunctions-stepfunctions-the-startexecution-accessdeniedexception-message-omits-the-getrequestauthorizationdetails.md asked for the trailer to be ADDED to a states:StartExecution denial where its recording carried one (an assumed-role caller with a grant scoped to another machine ARN); its fix appears to have made the trailer unconditional on this path, which is what this check trips on — both recordings must pass together. The open issues 20261126T141645Z-iam-2-net-new-causes-the-accessdenied-authorization.md (cause 1) and 20261126T150000Z-iam-3-causes-still-open-access-key-id-class-denial-trailer-and-unpublished-policy-arn.md (cause 2) analyse the same per-class split for `iam`'s own denials, are filed under a different service and carry none of this replay key, so they do not cover it. The sibling issue filed in this same pass for `events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions` reports the same component from the other heading; they share one fix but are separate work items because an issue carries one service token.

Traces: lambda__sqs__stepfunctions.lambda-start-sfn-missing-permission-negative.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1641/1931 passed (85.0%), 247 mismatched, 43 errored, 0 skipped, bootstrap_signal false. Service heading `### lambda__sqs__stepfunctions`, this check [mismatch], not ALREADY FILED and not OWNED.

[mismatch] lambda__sqs__stepfunctions.lambda-start-sfn-missing-permission-negative
  check_lambda__sqs__stepfunctions_lambda_start_sfn_missing_permission_negative.py, line 183 in run:
    assert confirm_payload.get("message") == expected_message

EXPECTED (AWS), with <principal> = arn:aws:sts::<account>:assumed-role/<lambda-role>/<function-name> and <sm_arn> the state machine the handler named:
  'User: <principal> is not authorized to perform: states:StartExecution on resource: <sm_arn> because no identity-based policy allows the states:StartExecution action'

ACTUAL (emulator): the identical sentence plus the trailer. Observed (account id, role/session names, machine name and authorization id are per-run values filling the template; the fixed text is the requirement):
  'User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-role-lambda-<id>/sim2real-xsvc-fn-<id> is not authorized to perform: states:StartExecution on resource: arn:aws:states:us-west-2:000000000000:stateMachine:sm-noperm-<id> because no identity-based policy allows the states:StartExecution action. Go to https://us-west-2.console.aws.amazon.com/iam/home?region=us-west-2#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>'

The granted leg (role holds states:StartExecution on the machine ARN) and the restored leg both pass — the identical SDK call starts and finishes an execution — so the authorization decision and the data path are right; the divergence is the refusal's message text only. Error.Code is 'AccessDeniedException' in both expectation and observation.

Model grounding: smithy_query query=operation operation=StartExecution on services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json — modelled errors are ExecutionAlreadyExists, ExecutionLimitExceeded, InvalidArn, InvalidExecutionInput, InvalidName, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDeleting, StateMachineDoesNotExist, ValidationException (all client/400). No AccessDeniedException and no message member is modelled, so the message is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Re-run the check id in trace_ids (report heading `lambda__sqs__stepfunctions`).
3. Or directly, against the emulator:
   a. CreateRole R trusting states.amazonaws.com; CreateStateMachine(name=<sm>, definition={"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}, roleArn=R).
   b. CreateRole L trusting lambda.amazonaws.com; PutRolePolicy on L allowing states:StartExecution on <sm>; CreateFunction with role L whose handler calls boto3 stepfunctions.start_execution(stateMachineArn=<sm>) and returns the error code and message on failure. Invoke it and confirm the execution starts (positive control).
   c. DeleteRolePolicy on L, then invoke the identical function again. Expect Error.Code 'AccessDeniedException' and a message ENDING at '... because no identity-based policy allows the states:StartExecution action'. Observed: the '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>' sentence is appended.
   d. Confirm no new execution appears via ListExecutions(stateMachineArn=<sm>), then re-attach the policy and confirm the identical call succeeds again.
4. Regression guard: the recording behind the FIXED issue 20261127T173710Z (an assumed-role caller whose grant names a different state-machine ARN) must KEEP its trailer, so the fix must discriminate denial classes rather than toggle the trailer for the whole operation.
