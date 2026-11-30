Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains
Issue-Key: cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains|_teardown#17|AssertionError|raise AssertionError("teardown left residue: " + "; ".join(errors))
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__lambda__sqs: a deleted stack's AWS::IAM::Role survives it — the cdk-<qualifier>-deploy-role-<account>-<region> bootstrap role is still resolvable in IAM 420s after the toolkit stack is gone

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStack

## Description
ONE net-new root cause, grounded in the failing behavioral check the suite report lists under `### cloudformation__lambda__sqs`. This check is distinct from the other cloudformation__lambda__sqs failures (every one of those is reported OWNED by an open issue): it fails in TEARDOWN, after its body ran, on a resource that outlives the stack that created it.

=== Cause 1 of 1: deleting a stack does not delete the AWS::IAM::Role resources it created, so the CDK bootstrap roles remain in IAM after the toolkit stack is gone ===
Failing check: cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains (1 check).

AWS: recorded behavior only for the CloudFormation side; the IAM side is Smithy-modeled (iam, awsQuery — DeleteRole takes RoleName (required, roleNameType, @length 1-64, @pattern ^[\w+=,.@-]+$) and answers an EMPTY output with HTTP 200; GetRole takes RoleName (required) and answers NoSuchEntityException, httpError 404, awsQueryError code NoSuchEntity, for a role that does not exist). Deleting a stack deletes every resource the stack owns whose DeletionPolicy is the default Delete, including its AWS::IAM::Role resources — for the CDKToolkit stack that is the cdk-<qualifier>-* role family (deploy-role, file-publishing-role, image-publishing-role, lookup-role, cfn-exec-role, each named cdk-<qualifier>-<purpose>-<account>-<region>). Once the stack reaches DELETE_COMPLETE, IAM GetRole for those names answers HTTP 404 / NoSuchEntity and ListRoles no longer returns them. The invariant is: nothing a deleted stack owned survives it.
Emulator: after the check's teardown deletes the deployed stack and the toolkit stack, the bootstrap deploy role still resolves in IAM. The teardown polls for 420s and then reports `teardown left residue: bootstrap remnants still present after 420.0s: ["bootstrap roles ['cdk-<qualifier>-deploy-role-<account>-<region>']"]`. The qualifier, account and region in that name are per-run values; the surviving-role condition is the defect. (The open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md mentions leaked bootstrap roles only as a side effect of a half-built toolkit stack, and its cause 2 covers ROLLBACK of a failed CREATE, not deletion of a stack; neither carries this check's replay key and the suite reports this check as neither blocked nor owned. Hypothesis: the same role-deletion gap is what leaks roles in both the rollback and the delete path, so one fix may close both — but the deletion path is what this check exercises.)
Why: a client relying on AWS's behavior treats DELETE_COMPLETE as "nothing was left behind": it then re-bootstraps or redeploys with the same qualifier and is refused EntityAlreadyExists on a role no stack owns any more, and repeated create/destroy cycles silently accumulate orphan IAM principals that no `delete-stack` will ever remove. Automated teardown in CI never converges.
Fix: CloudFormation's stack-deletion path for AWS::IAM::Role — the resource handler's delete must detach the role's managed policies, delete its inline policies and then call DeleteRole, and the stack must not report DELETE_COMPLETE while a resource it owns is still resolvable at its owning service.
Traces: cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1648/1931 passed (85.3%), 240 mismatched, 43 errored, 0 skipped, bootstrap_signal false. cloudformation and iam both answer (hundreds of their checks pass).

[mismatch] cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains
  check_cloudformation__lambda__sqs_cdk_deploy_lambda_sqs_event_source_processes_and_drains.py:111 in run -> _teardown(ctx, stack_name, staging, toolkit, qualifier, account, fn_names)
  check_...py:385 in _teardown -> raise AssertionError("teardown left residue: " + "; ".join(errors))
  AssertionError: teardown left residue: bootstrap remnants still present after 420.0s: ["bootstrap roles ['cdk-<qualifier>-deploy-role-<account>-<region>']"]

Expected (AWS): after the toolkit stack is deleted, iam.GetRole(RoleName='cdk-<qualifier>-deploy-role-<account>-<region>') -> HTTP 404 with awsQueryError code NoSuchEntity, and the role is absent from ListRoles.
Actual (emulator): the role is still resolvable for the whole 420s teardown window; the stack is gone but its AWS::IAM::Role is not.

Model grounding — smithy_query on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: DeleteRole input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$}, output_shape Unit, errors ConcurrentModification(409)/DeleteConflict(409)/LimitExceeded(409)/NoSuchEntity(404)/ServiceFailure(500)/UnmodifiableEntity(400); GetRole input {RoleName required}, output {Role required}, errors NoSuchEntity(404)/ServiceFailure(500). The CloudFormation deletion semantics are recorded behavior only.

## Steps to Reproduce
1. Clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction without CDK: cloudformation.CreateStack(StackName='s-<unique>', Capabilities=['CAPABILITY_NAMED_IAM']) with one AWS::IAM::Role carrying an explicit RoleName='r-<unique>' and a trust policy for cloudformation.amazonaws.com. Wait for CREATE_COMPLETE and confirm iam.GetRole(RoleName='r-<unique>') answers 200.
3. cloudformation.DeleteStack(StackName='s-<unique>') and wait for DELETE_COMPLETE (or for DescribeStacks to report the stack gone).
4. Call iam.GetRole(RoleName='r-<unique>').
   Expected: HTTP 404 with error code NoSuchEntity — the deleted stack left no role.
   Observed: HTTP 200 with the Role.
5. End to end: `cdk bootstrap aws://<account>/<region> --qualifier <q>`, then delete the CDKToolkit stack, then poll iam for 'cdk-<q>-deploy-role-<account>-<region>'. Expected: absent. Observed: still present.
6. Re-replay cloudformation__lambda__sqs.cdk-deploy-lambda-sqs-event-source-processes-and-drains and confirm it passes.
