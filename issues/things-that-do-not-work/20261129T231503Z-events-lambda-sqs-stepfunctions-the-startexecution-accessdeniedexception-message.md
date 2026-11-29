Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions
Issue-Key: events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions|run#20|AssertionError|assert states_error == (
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# events__lambda__sqs__stepfunctions: the StartExecution AccessDeniedException message appends the authorization-details trailer to an implicit-deny refusal whose recording carries none

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
ONE root cause, grounded in the single failing check under the `events__lambda__sqs__stepfunctions` heading. The replay marks it neither ALREADY FILED nor OWNED by an open issue.

=== Cause 1 of 1: the states:StartExecution implicit-deny AccessDeniedException message is emitted with the console-URL / GetRequestAuthorizationDetails trailer, which this denial class does not carry ===

AWS: recorded behavior only — Smithy models no message text and no authorization error for this operation. smithy_query on services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json: `StartExecution` (input stateMachineArn required/Arn @length 1-256, name @length 1-80, input SensitiveData @length 0-262144, traceHeader) models ExecutionAlreadyExists, ExecutionLimitExceeded, InvalidArn, InvalidExecutionInput, InvalidName, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDeleting, StateMachineDoesNotExist and ValidationException — all client/400. `AccessDeniedException` is the authorization layer's service-common error (HTTP 400 for Step Functions' awsJson protocol, Error.Code `AccessDeniedException`), and its text is recorded behavior only. For THIS denial class — a caller whose identity holds no `states:StartExecution` grant at all (implicit deny), here the Lambda function's own execution-role session — the recorded Error.Message is ONE sentence and nothing after it. Fixed text: `User: <caller-arn> is not authorized to perform: states:StartExecution on resource: <stateMachineArn> because no identity-based policy allows the states:StartExecution action`. Variable parts, taken from the signed request and emulator state: <caller-arn> is the assumed-role session ARN of the caller (`arn:aws:sts::<account>:assumed-role/<role-name>/<session-name>`) and <stateMachineArn> the ARN the request named. The HTTP status and Error.Code the emulator serves are correct and are not at issue.

Emulator: the deny-reason sentence is byte-for-byte right, and then a second sentence AWS did not send for this denial is appended: `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>`. The <authorization-id> inside it is a per-run token and is NOT the defect; the defect is the presence of the whole sentence. The same replay proves the trailer is not a blanket property of a denial: in the SAME check, with the SAME caller session and the SAME handler code, the `events:PutEvents` implicit-deny message ends at `... because no identity-based policy allows the events:PutEvents action` and matches exactly — only the Step Functions refusal path appends the trailer. The allow/deny decision itself is right: the check's positive-control twin role, granted exactly `events:PutEvents` and `states:StartExecution`, is allowed both calls, and the negative leg is correctly refused with Error.Code `AccessDeniedException`.

Why: a client relying on AWS's behavior matches, logs or asserts on the denial text, and policy-troubleshooting tooling parses it. It is handed text AWS never sent for this refusal class, so message-equality assertions and diagnostics built against real AWS break even though status and code match, and an operator is pointed at an authorization id that identifies nothing. Because the sibling denial class needs the trailer PRESENT, a blanket choice in either direction leaves half the corpus wrong.

Fix: the Step Functions authorization-refusal serializer — the shared `AccessDeniedException` body builder the sfn operation handlers call. The trailer must be emitted per denial class/recording, not unconditionally.

Related already-filed work, none of which carries this check's replay key: the FIXED issue 20261127T173710Z-iam-stepfunctions-stepfunctions-the-startexecution-accessdeniedexception-message-omits-the-getrequestauthorizationdetails.md asked for the trailer to be ADDED to a states:StartExecution denial (an assumed-role caller holding a grant scoped to a DIFFERENT state-machine ARN) where it was missing; its fix appears to have made the trailer unconditional on this path, which is what this check now trips on — closing this cause must keep that recording's trailer while dropping it here, so the two must be discriminated by denial class rather than switched on or off together. The open issues 20261126T141645Z-iam-2-net-new-causes-the-accessdenied-authorization.md (cause 1) and 20261126T150000Z-iam-3-causes-still-open-access-key-id-class-denial-trailer-and-unpublished-policy-arn.md (cause 2) analyse exactly this per-class split for the `iam` service's own denials; they are filed under a different service, carry none of this check's replay keys and therefore do not cover it.

Traces: events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1641/1931 passed (85.0%), 247 mismatched, 43 errored, 0 skipped, bootstrap_signal false. Service heading `### events__lambda__sqs__stepfunctions`, this check [mismatch], not ALREADY FILED and not OWNED.

[mismatch] events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions
  check_events__lambda__sqs__stepfunctions_lambda_sdk_denied_without_role_permissions.py, line 115 in run:
    assert states_error == (
        "An error occurred (AccessDeniedException) when calling the StartExecution operation: "
        f"User: {principal} is not authorized to perform: states:StartExecution on resource: "
        f"{sm_arn} because no identity-based policy allows the states:StartExecution action"
    ), payload

EXPECTED (AWS), with <principal> = arn:aws:sts::<account>:assumed-role/<lambda-role>/<function-name> and <sm_arn> the state machine the handler named:
  'An error occurred (AccessDeniedException) when calling the StartExecution operation: User: <principal> is not authorized to perform: states:StartExecution on resource: <sm_arn> because no identity-based policy allows the states:StartExecution action'

ACTUAL (emulator): the identical sentence, then the appended trailer. Observed payload (account id, role/session names, machine name and authorization id are per-run values filling the template; the sentences' fixed text is the requirement):
  'DENIED:ClientError:An error occurred (AccessDeniedException) when calling the StartExecution operation: User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-role-lambda-<id>/sim2real-xsvc-fn-<id> is not authorized to perform: states:StartExecution on resource: arn:aws:states:us-west-2:000000000000:stateMachine:sm-target<id> because no identity-based policy allows the states:StartExecution action. Go to https://us-west-2.console.aws.amazon.com/iam/home?region=us-west-2#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>'

CONTROL IN THE SAME RUN — the EventBridge leg of the same payload, same caller session, passed its equality assertion (line 109) with NO trailer:
  'DENIED:ClientError:An error occurred (AccessDeniedException) when calling the PutEvents operation: User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-role-lambda-<id>/sim2real-xsvc-fn-<id> is not authorized to perform: events:PutEvents on resource: arn:aws:events:us-west-2:000000000000:event-bus/default because no identity-based policy allows the events:PutEvents action'
So the divergence is confined to the Step Functions refusal path, not to the shared denial decision.

Positive control (passed): a twin role granting exactly events:PutEvents on the default bus ARN and states:StartExecution on its own machine ARN runs the same handler code and reports ALLOWED for both calls.

Model grounding: smithy_query query=operation operation=StartExecution on services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json — errors are ExecutionAlreadyExists, ExecutionLimitExceeded, InvalidArn, InvalidExecutionInput, InvalidName, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDeleting, StateMachineDoesNotExist, ValidationException (all client/400). No AccessDeniedException and no message text is modelled, so the quoted sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Re-run the check id in trace_ids (report heading `events__lambda__sqs__stepfunctions`).
3. Or directly, against the emulator:
   a. CreateRole R trusting states.amazonaws.com, then CreateStateMachine(name=<sm>, definition={"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}, roleArn=R).
   b. CreateRole L trusting lambda.amazonaws.com with NO inline or attached policy at all, and CreateFunction with role L whose handler calls boto3 stepfunctions.start_execution(stateMachineArn=<sm>) and reports the exception text.
   c. Invoke the function and read the reported text. Expect Error.Code 'AccessDeniedException' and the message to END at '... because no identity-based policy allows the states:StartExecution action'. Observed: the '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>' sentence is appended.
   d. In the same handler, call boto3 events.put_events(...) with the same role and confirm its denial message ends at '... action' with no trailer — the asymmetry is the evidence that the Step Functions path, not the denial decision, is wrong.
   e. Confirm no execution starts: ListExecutions(stateMachineArn=<sm>) must stay empty.
4. Regression guard: the recording in the FIXED issue 20261127T173710Z (an assumed-role caller whose states:StartExecution grant names a DIFFERENT state-machine ARN) must KEEP the trailer. Both must pass together, so the trailer has to be selected per denial class rather than switched on or off for the whole operation.
