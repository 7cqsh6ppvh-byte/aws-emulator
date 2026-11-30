Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudwatch__logs.cdk-deploy-log-metric-filter-alarm-ignores-non-matching-events
Issue-Key: cloudformation__cloudwatch__logs.cdk-deploy-log-metric-filter-alarm-ignores-non-matching-events|_bootstrap#10|AssertionError|assert done.returncode == 0, (
Issue-Commit: feaab6452a0ec8f55e1bd722a6dcb14d89723372

# cloudformation__cloudwatch__logs: `cdk bootstrap` exits 1 because IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so the CDK-deployed log-metric-filter alarm scenario never runs

> _Note: this issue was identified against the code base at commit `feaab6452a0ec8f55e1bd722a6dcb14d89723372`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause, grounded in 1 failing check (Cause 1 of 1).

NOTE ON OWNERSHIP: the open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md describes this same defect as its cause 1 and lists 34 check ids, but it does NOT carry this check's id or its replay key, and the suite did NOT mark this failure OWNED or ALREADY FILED. It is therefore filed here so this check has a re-replayable owner. A fixer closing that issue should treat this as the same defect and verify with the id in trace_ids. The related catalog filings 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md (AWSCodeCommitPowerUser) and 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md do not carry it either.

Cause 1 of 1: the emulator's IAM AWS-managed-policy catalog has no entry for the published policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, and the attach path reports that catalog gap as entity absence. The CDK bootstrap template (CDKToolkit) attaches that policy to its DeploymentActionRole, so the AWS::IAM::Role create fails, the toolkit stack update fails and `cdk bootstrap` exits 1 — the check dies in its bootstrap step before a single CloudWatch/Logs assertion is reached.
Failing check for this cause: cloudformation__cloudwatch__logs.cdk-deploy-log-metric-filter-alarm-ignores-non-matching-events.

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy takes RoleName (required, roleNameType, @length 1-64, @pattern ^[\w+=,.@-]+$) and PolicyArn (required, arnType, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing attachable policy; its modeled errors are InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity) and ServiceFailureException (500/ServiceFailure). No message text is modelled, so the sentence is recorded behavior only: NoSuchEntity carries the fixed text `Policy ` + ` does not exist or is not attachable.` with the request's PolicyArn as its only variable part, and AWS raises it only for an ARN that resolves to NO policy. AWSCloudFormationReadOnlyAccess IS a policy AWS publishes in the `aws` namespace at the root path, so in AWS the attach answers 200, the AWS::IAM::Role reaches CREATE_COMPLETE, the CDKToolkit stack reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404 with error code NoSuchEntity and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` CloudFormation's AWS::IAM::Role handler surfaces it as a resource failure with HandlerErrorCode NotFound and ResourceStatusReason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"`; the toolkit stack update fails on logical resource DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound' and the CLI exits 1. The request id, the per-run qualifier and the toolkit stack name are per-run values and are not part of the requirement; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment at all, so no CDK-synthesised deployment is reachable — here, a deployed AWS::Logs::MetricFilter plus AWS::CloudWatch::Alarm whose non-matching-line behaviour is the thing under test is never created. The refusal also misleads in the most damaging direction: a real, attachable AWS-published ARN is reported as nonexistent, so a correct template reads as a caller typo.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachRolePolicy/AttachUserPolicy/AttachGroupPolicy handlers that consult it — the catalog must carry the published `aws`-namespace policies (AWSCloudFormationReadOnlyAccess at the root path, alongside the other CDK bootstrap policies), and the handlers must not report "published but absent from the emulator's catalog" as NoSuchEntity.
Traces: cloudformation__cloudwatch__logs.cdk-deploy-log-metric-filter-alarm-ignores-non-matching-events, failing at check line 61 -> _bootstrap line 257 (`assert done.returncode == 0`).

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 1071/1450 passed (73.9%), 296 mismatched, 83 errored, bootstrap_signal false. Service heading cloudformation__cloudwatch__logs: 2/3 (67%), 1 failed — this id is the only failure under that heading and it is marked neither OWNED nor ALREADY FILED.

[mismatch] cloudformation__cloudwatch__logs.cdk-deploy-log-metric-filter-alarm-ignores-non-matching-events
  File "check_cloudformation__cloudwatch__logs_cdk_deploy_log_metric_filter_alarm_ignores_non_matching_events.py", line 61, in run -> _bootstrap(ctx, qualifier, toolkit_stack)
  File same, line 257, in _bootstrap -> assert done.returncode == 0
  AssertionError: `cdk bootstrap` exited 1; output tail:
    deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    sim2real-cdktk-<id>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is
      not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

Expected (AWS): iam AttachRolePolicy(RoleName=<DeploymentActionRole physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body, the policy then listed by ListAttachedRolePolicies; AWS::IAM::Role CREATE_COMPLETE; CDKToolkit stack CREATE_COMPLETE; `cdk bootstrap` exit 0; the check then proceeds to `cdk deploy`, reads the stack outputs (LogGroupName, AlarmName, ContrastAlarmName), confirms the graded alarm starts OK/INSUFFICIENT_DATA and that log lines carrying no "ERROR" substring leave it out of ALARM while the contrast "INFO" filter alarms.
Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; resource create/update failure with HandlerErrorCode NotFound; `cdk bootstrap` exit 1; no CloudWatch or Logs assertion in the check is ever reached.

Smithy consulted (services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/...json): AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500). The message sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1; the id in trace_ids reproduces with ``cdk bootstrap` exited 1'.
2. Minimal reproduction without CDK: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}) — succeeds. Then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200 with an empty output; ListAttachedRolePolicies then lists (arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, AWSCloudFormationReadOnlyAccess).
   Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack with Capabilities=['CAPABILITY_IAM'] and one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess']. Expected resource CREATE_COMPLETE and stack CREATE_COMPLETE; observed resource create failure with HandlerErrorCode NotFound and the 404 message above.
4. End to end: run `cdk bootstrap aws://<account>/<region> --qualifier <q> --toolkit-stack-name <name>`. Expected exit 0 with the CDKToolkit stack CREATE_COMPLETE; observed exit 1 failing on logical resource DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
5. Re-replay the id in trace_ids. Note that fixing this unblocks the body of the check, which has never run past its bootstrap step, so further assertions about the metric filter and the two alarms may then surface; those are separate findings, not this issue.
