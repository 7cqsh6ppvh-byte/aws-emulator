Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker.deploy-endpoint-cfn-serves-inference-component sagemaker.deploy-notebook-instance-cfn-presigned-url-succeeds sagemaker.deploy-notebook-instance-cloudformation-presigned-url-accessible sagemaker.send-pipeline-execution-step-success-spent-callback-token-rejected sagemaker.send-pipeline-execution-step-failure-spent-callback-token-rejected
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker.deploy-endpoint-cfn-serves-inference-component|run#17|AssertionError|assert stack["StackStatus"] == "CREATE_COMPLETE", (
Issue-Key: sagemaker.deploy-notebook-instance-cfn-presigned-url-succeeds|_deploy_cfn#8|WaiterError|waiter.wait(StackName=stack_name, WaiterConfig={"Delay": 2, "MaxAttempts": 900})
Issue-Key: sagemaker.deploy-notebook-instance-cloudformation-presigned-url-accessible|_deploy_cfn#4|WaiterError|waiter.wait(StackName=stack_name, WaiterConfig={"Delay": 2, "MaxAttempts": 450})
Issue-Key: sagemaker.send-pipeline-execution-step-success-spent-callback-token-rejected|run#28|AssertionError|assert code == "ValidationException", f"reusing a spent token: expected ValidationException, got {code!r}"
Issue-Key: sagemaker.send-pipeline-execution-step-failure-spent-callback-token-rejected|run#29|AssertionError|assert code == "ValidationException", f"a spent token must be refused as ValidationException, got {code!r}"
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# sagemaker: 4 net-new causes — CloudFormation-deployed SageMaker stacks roll back because the IAM AWS-managed policy AmazonSageMakerFullAccess is not attachable, and a spent Callback token is refused as ConflictException instead of ValidationException

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendPipelineExecutionStepSuccess, SendPipelineExecutionStepFailure, CreateStack (AWS::IAM::Role / AWS::SageMaker::NotebookInstance)

## Description
Four net-new root causes in the emulated SageMaker surface, all grounded in failing checks the suite lists under `### sagemaker`. Each must be closed before this issue is submitted.

=== Cause 1 of 4: a CloudFormation stack whose execution role attaches the published AWS-managed policy arn:aws:iam::aws:policy/AmazonSageMakerFullAccess rolls back, so no SageMaker deploy-by-template scenario can stand up ===
AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (@required) and `PolicyArn` (@required, arnType @length 20-2048) and answers HTTP 200 with an empty body when the ARN names an existing, attachable policy; its modeled errors are InvalidInputException, LimitExceededException, NoSuchEntityException (404/`NoSuchEntity`, message `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.` with the request's PolicyArn as the only variable part), PolicyNotAttachableException and UnmodifiableEntityException. `NoSuchEntity` is reserved for an ARN that resolves to NO policy. `AmazonSageMakerFullAccess` IS published by AWS in the `aws` namespace at the root path (`arn:aws:iam::aws:policy/AmazonSageMakerFullAccess`, no `/service-role/` segment), so an `AWS::IAM::Role` carrying it in `ManagedPolicyArns` creates successfully and the stack reaches CREATE_COMPLETE.
Emulator: the role resource fails and the stack ends ROLLBACK_COMPLETE. The resource handler reason is, verbatim from the replay: `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AmazonSageMakerFullAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>) (SDK Attempt Count: 1)"` with `HandlerErrorCode: NotFound`, and the stack-level reason `The following resource(s) failed to create: [<role logical id>].` (the logical id and request/token ids are per-run values, not part of the requirement; the fixed text is the sentence template and the 404/`NoSuchEntity` classification). So the emulator's catalog of AWS-managed policies does not contain this entry and the attach path treats catalog-absence as entity-absence.
Why: every realistic SageMaker template (console, CDK, Terraform, the AWS docs' own samples) grants the execution role `AmazonSageMakerFullAccess` by ARN. A client gets a rolled-back stack and an error saying its ARN does not exist, when the ARN is correct — so the whole deploy-a-model/endpoint/notebook-by-template path is unreachable and the failure points the user at a non-existent typo.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy` handler (plus the CloudFormation `AWS::IAM::Role` ManagedPolicyArns provisioner that calls it) — the catalog must contain the published `aws`-namespace policies including `AmazonSageMakerFullAccess` at the root path, and the handler must not report a policy published in that namespace as `NoSuchEntity`. Open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md reports the identical catalog gap for `AWSCodeCommitPowerUser`, but it carries none of this issue's replay keys and does not mention `AmazonSageMakerFullAccess` or the CloudFormation rollback it causes.
Traces: sagemaker.deploy-endpoint-cfn-serves-inference-component.

=== Cause 2 of 4: a CloudFormation stack deploying AWS::SageMaker::NotebookInstance with its execution role never reaches CREATE_COMPLETE — it ends ROLLBACK_COMPLETE ===
AWS: recorded behavior only for the stack outcome — a stack of one `AWS::IAM::Role` (trusting sagemaker.amazonaws.com, `ManagedPolicyArns: [arn:aws:iam::aws:policy/AmazonSageMakerFullAccess]`) plus one `AWS::SageMaker::NotebookInstance` (InstanceType ml.t3.medium, RoleArn from Fn::GetAtt on the role) created with `Capabilities=[CAPABILITY_IAM]` reaches CREATE_COMPLETE, the notebook then reaches `NotebookInstanceStatus: InService`, and CreatePresignedNotebookInstanceUrl returns an `AuthorizedUrl` the notebook's HTTPS front door accepts with a status < 400.
Emulator: the `stack_create_complete` waiter terminates on `ROLLBACK_COMPLETE` (`For expression "Stacks[].StackStatus" we matched expected path: "ROLLBACK_COMPLETE" at least once`), so neither check reaches its notebook or presigned-URL assertions. The waiter does not surface the per-resource reason; because both templates carry exactly the `ManagedPolicyArns` of cause 1, this is most likely the SAME catalog gap — Hypothesis: fixing cause 1 clears it. It is listed separately because the replay did not surface the resource-level reason, so it must be re-replayed to confirm rather than assumed closed.
Why: the notebook-by-template deploy path, including the presigned-URL front door that follows it, is entirely unusable: a client gets a rolled-back stack with no notebook.
Fix: whatever resource provisioner fails in these two stacks — first confirm it is the `AWS::IAM::Role` ManagedPolicyArns attach of cause 1; if not, the `AWS::SageMaker::NotebookInstance` resource provisioner's create path.
Traces: sagemaker.deploy-notebook-instance-cfn-presigned-url-succeeds, sagemaker.deploy-notebook-instance-cloudformation-presigned-url-accessible.

=== Cause 3 of 4: SendPipelineExecutionStepSuccess with an already-spent callback token is refused as ConflictException, where AWS refuses it as ValidationException naming the step ===
AWS: Smithy — `SendPipelineExecutionStepSuccess` input `CallbackToken` (@required, @length 10..10, @pattern ^[a-zA-Z0-9]+$), `OutputParameters` (@length 0..50); modeled errors ConflictException, ResourceLimitExceeded, ResourceNotFound (all client, HTTP 400). The code AWS returns once the step has already been completed by that token is recorded behavior only: HTTP 400 with error code `ValidationException` and a message of the form `Step <StepName> <...> cannot be succeeded as it is not in Executing or Stopping statuses.` — fixed text is the leading `Step ` and the trailing ` cannot be succeeded as it is not in Executing or Stopping statuses.`; the variable part is the step's name taken from the pipeline definition (and the step/execution identifier the middle carries). The call must change nothing: the step stays `Succeeded` with the OutputParameters of the first, winning call.
Emulator: the second call is refused with error code `ConflictException`. The check asserts the code first, so the emulator's message for this refusal was not captured — the fix must deliver AWS's code AND the sentence above, not just one of them.
Why: the callback worker pattern retries; a worker that answers twice (at-least-once delivery, a retry after a timeout) branches on the refusal code. AWS's `ValidationException` says "the step is no longer awaiting an answer" and is a terminal, non-retryable outcome, while `ConflictException` reads as a transient concurrency conflict that SDK/user retry policies will re-attempt — so a correct worker loops instead of acknowledging, and code catching ValidationException to treat the token as spent never fires.
Fix: the `SendPipelineExecutionStepSuccess` handler's token-resolution branch (the shared callback-token resolver's "step not in Executing/Stopping" path) — it must raise the ValidationException shape with AWS's sentence built from the step's name, not ConflictException.
Traces: sagemaker.send-pipeline-execution-step-success-spent-callback-token-rejected.

=== Cause 4 of 4: SendPipelineExecutionStepFailure with an already-spent callback token is refused as ConflictException, where AWS refuses it as ValidationException naming the step ===
AWS: Smithy — `SendPipelineExecutionStepFailure` input `CallbackToken` (@required, @length 10..10, @pattern ^[a-zA-Z0-9]+$), `FailureReason` (String256, @length 0..256); modeled errors ConflictException, ResourceLimitExceeded, ResourceNotFound. Recorded behavior only for the spent-token code: HTTP 400, error code `ValidationException`, message `Step <StepName> <...> cannot be failed as it is not in Executing or Stopping statuses.` — same template as cause 3 with `failed` in place of `succeeded`. The refused call changes nothing: the step stays `Failed` with the FailureReason of the first call.
Emulator: the second call is refused with error code `ConflictException` (message not captured, as in cause 3).
Why: this is the abort half of the Callback step — the path a worker uses to fail a pipeline. A retried abort gets a code that reads as retryable, so the worker cannot tell "already aborted" from "try again" and either spins or reports a spurious failure of its own.
Fix: the `SendPipelineExecutionStepFailure` handler's token-resolution branch — the same shared resolver as cause 3; both call sites must word their own verb (`succeeded` / `failed`) in AWS's sentence and raise ValidationException.
Traces: sagemaker.send-pipeline-execution-step-failure-spent-callback-token-rejected.

Related open issue that does NOT cover causes 3 and 4: 20261127T165701Z-sagemaker-not-found-and-callback-token-refusals-are.md covers the UNKNOWN-token refusal (ResourceNotFound where AWS answers AccessDeniedException) on these same two operations; the spent-token refusal of a token that DID name a waiting step is a different branch and carries none of its keys.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the booted emulator. Per-run names, logical ids, request ids and tokens below are environment values, not requirements.

Cause 1 — [mismatch] sagemaker.deploy-endpoint-cfn-serves-inference-component:
  AssertionError: stack did not reach CREATE_COMPLETE: expected CREATE_COMPLETE, got ROLLBACK_COMPLETE (The following resource(s) failed to create: [ExecRole]. ); failed resources: ['ExecRole: Resource handler returned message: "Policy arn:aws:iam::aws:policy/AmazonSageMakerFullAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: 8381c91c-2897-661f-02ee-eed26be6c7af) (SDK Attempt Count: 1)" (RequestToken: 19546a2b-acdd-4671-b8d4-de69bfaa6b5f, HandlerErrorCode: NotFound)']
  Expected (AWS): the role creates (AttachRolePolicy -> HTTP 200, empty body) and the stack reaches CREATE_COMPLETE.
  Actual (emulator): HTTP 404, code NoSuchEntity, message 'Policy arn:aws:iam::aws:policy/AmazonSageMakerFullAccess does not exist or is not attachable.' surfaced as the resource's failure reason; stack ROLLBACK_COMPLETE.

Cause 2 — [error] sagemaker.deploy-notebook-instance-cfn-presigned-url-succeeds and [error] sagemaker.deploy-notebook-instance-cloudformation-presigned-url-accessible, both identically:
  botocore.exceptions.WaiterError: Waiter StackCreateComplete failed: Waiter encountered a terminal failure state: For expression "Stacks[].StackStatus" we matched expected path: "ROLLBACK_COMPLETE" at least once
  Both templates declare an AWS::IAM::Role with ManagedPolicyArns ['arn:aws:iam::aws:policy/AmazonSageMakerFullAccess'] and an AWS::SageMaker::NotebookInstance (ml.t3.medium) whose RoleArn is Fn::GetAtt on that role, created with Capabilities=['CAPABILITY_IAM'].
  Expected (AWS): CREATE_COMPLETE, then NotebookInstanceStatus 'InService', then CreatePresignedNotebookInstanceUrl's AuthorizedUrl accepted with HTTP < 400.
  Actual (emulator): ROLLBACK_COMPLETE; the checks never reach the notebook or URL assertions.

Cause 3 — [mismatch] sagemaker.send-pipeline-execution-step-success-spent-callback-token-rejected:
  The check completes the Callback step once (SendPipelineExecutionStepSuccess with OutputParameters [{'Name': 'Verdict', 'Value': 'approved'}]; the execution reaches Succeeded and the step records the output), then re-sends the same token.
  AssertionError: reusing a spent token: expected ValidationException, got 'ConflictException'
  Expected (AWS): HTTP 400, code ValidationException, message starting 'Step AwaitApproval ' and ending ' cannot be succeeded as it is not in Executing or Stopping statuses.'
  Actual (emulator): code ConflictException (message not observed — the code assertion fires first).

Cause 4 — [mismatch] sagemaker.send-pipeline-execution-step-failure-spent-callback-token-rejected:
  The check fails the Callback step once (SendPipelineExecutionStepFailure with a FailureReason; the execution reaches Failed and the step records the reason), then re-sends the same token.
  AssertionError: a spent token must be refused as ValidationException, got 'ConflictException'
  Expected (AWS): HTTP 400, code ValidationException, message starting 'Step AwaitSignoff ' and ending ' cannot be failed as it is not in Executing or Stopping statuses.'
  Actual (emulator): code ConflictException (message not observed).

## Steps to Reproduce
Against the booted emulator with boto3 pointed at it:

Causes 1 and 2:
1. cloudformation.CreateStack(StackName=<any>, Capabilities=['CAPABILITY_IAM'], TemplateBody of: an AWS::IAM::Role with AssumeRolePolicyDocument trusting Service sagemaker.amazonaws.com and ManagedPolicyArns ['arn:aws:iam::aws:policy/AmazonSageMakerFullAccess'], plus any SageMaker resource (AWS::SageMaker::Model/EndpointConfig/Endpoint, or AWS::SageMaker::NotebookInstance with InstanceType ml.t3.medium) whose RoleArn is Fn::GetAtt on that role).
2. Wait with the stack_create_complete waiter.
   Expected: CREATE_COMPLETE.
   Observed: ROLLBACK_COMPLETE; DescribeStackEvents shows the role resource CREATE_FAILED with 'Policy arn:aws:iam::aws:policy/AmazonSageMakerFullAccess does not exist or is not attachable. (Service: Iam, Status Code: 404 ...)', HandlerErrorCode NotFound.
3. Equivalently, direct: iam.CreateRole(...) then iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AmazonSageMakerFullAccess') — expected HTTP 200 and the policy listed by ListAttachedRolePolicies; observed 404 NoSuchEntity.
4. Replay sagemaker.deploy-endpoint-cfn-serves-inference-component (cause 1), sagemaker.deploy-notebook-instance-cfn-presigned-url-succeeds and sagemaker.deploy-notebook-instance-cloudformation-presigned-url-accessible (cause 2); for cause 2 capture DescribeStackEvents to confirm whether the failing resource is the role (same as cause 1) or the notebook instance.

Cause 3:
1. CreatePipeline with a Callback step (SqsQueueUrl of an SQS queue the pipeline role may send to) and StartPipelineExecution.
2. Read the step's CallbackToken (from the queued message or ListPipelineExecutionSteps -> Metadata.Callback.CallbackToken).
3. sm.send_pipeline_execution_step_success(CallbackToken=<token>, OutputParameters=[{'Name':'Verdict','Value':'approved'}]) — succeeds; the execution reaches Succeeded.
4. Repeat step 3 with the same token.
   Expected: HTTP 400 ValidationException, 'Step <StepName> ... cannot be succeeded as it is not in Executing or Stopping statuses.', and the step unchanged.
   Observed: HTTP 400 ConflictException.

Cause 4:
1-2. As cause 3.
3. sm.send_pipeline_execution_step_failure(CallbackToken=<token>, FailureReason=<any>) — succeeds; the execution reaches Failed.
4. Repeat step 3 with the same token.
   Expected: HTTP 400 ValidationException, 'Step <StepName> ... cannot be failed as it is not in Executing or Stopping statuses.', and the step unchanged.
   Observed: HTTP 400 ConflictException.
