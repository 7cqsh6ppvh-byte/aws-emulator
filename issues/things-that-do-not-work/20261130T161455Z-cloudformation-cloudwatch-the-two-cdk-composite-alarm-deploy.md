Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudwatch.cdk-deploy-composite-alarm-and-rule-requires-both-children-in-alarm cloudformation__cloudwatch.cdk-deploy-composite-alarm-or-rule-reflects-either-child-alarm
Issue-Key: cloudformation__cloudwatch.cdk-deploy-composite-alarm-and-rule-requires-both-children-in-alarm|_bootstrap#9|AssertionError|assert done.returncode == 0, (
Issue-Key: cloudformation__cloudwatch.cdk-deploy-composite-alarm-or-rule-reflects-either-child-alarm|_bootstrap#9|AssertionError|assert done.returncode == 0, (
Issue-Commit: feaab6452a0ec8f55e1bd722a6dcb14d89723372

# cloudformation__cloudwatch: the two CDK composite-alarm deploy checks never start — IAM AttachRolePolicy answers 404 NoSuchEntity for the published AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so `cdk bootstrap` fails at DeploymentActionRole

> _Note: this issue was identified against the code base at commit `feaab6452a0ec8f55e1bd722a6dcb14d89723372`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the emulator's IAM AWS-managed-policy catalog does not contain AWSCloudFormationReadOnlyAccess, so attaching that policy ARN to a role is refused as not-found. The CDK toolkit stack declares it in the ManagedPolicyArns of its DeploymentActionRole (AWS::IAM::Role), so `cdk bootstrap` fails while creating that resource and exits 1. Both CDK composite-alarm checks abort in their _bootstrap step and never reach the CloudWatch composite-alarm AND/OR rule behavior they exist to test.

AWS: iam:AttachRolePolicy with PolicyArn = arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess succeeds and returns an empty 200 body; AWSCloudFormationReadOnlyAccess is a published AWS-managed policy, present and attachable in every account, and is listed by ListPolicies(Scope='AWS') / readable by GetPolicy. Smithy (services/service-com-amazonaws-iam-awsidentitymanagementv20100508): AttachRolePolicy input RoleName (roleNameType, required, length 1..64, pattern ^[\w+=,.@-]+$) and PolicyArn (arnType, required, length 20..2048); output is empty (Unit); modeled errors NoSuchEntityException (httpError 404, awsQueryError NoSuchEntity), PolicyNotAttachableException (400), InvalidInputException (400), LimitExceededException (409), UnmodifiableEntityException (400), ServiceFailureException (500). NoSuchEntity is the correct answer only when the PolicyArn names no policy at all.

Emulator: the attach is refused with HTTP 404, error code NoSuchEntity, message whose fixed text is "Policy " + <PolicyArn> + " does not exist or is not attachable." (the PolicyArn is the only variable part, taken from the request). CloudFormation's AWS::IAM::Role handler surfaces it as `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, ...)" ... (HandlerErrorCode: NotFound)`; the DeploymentActionRole resource fails, the toolkit stack update rolls back with deploymentErrorCode 'IAMRole:NotFound', and the CDK CLI exits 1.

Why: a client cannot bootstrap or deploy any CDK application against this emulator, and cannot grant a role an AWS-managed policy by its published ARN. The refusal asserts that a policy AWS publishes does not exist, so the caller misreads a missing catalog entry as a bad template or a bad ARN, and every downstream behavior that depends on the deployed stack is unreachable.

Fix: the IAM service's AWS-managed-policy seed catalog (the data behind GetPolicy, ListPolicies Scope='AWS' and the attachability check in AttachRolePolicy / AttachUserPolicy / AttachGroupPolicy) must contain AWSCloudFormationReadOnlyAccess with its published document; the CloudFormation AWS::IAM::Role handler's ManagedPolicyArns path then completes. The 404/NoSuchEntity wording itself is correct for a genuinely absent policy and needs no change.

Adjacent OPEN issues report the same cause for other service buckets and none of them carries these two check ids: 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md, 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md, 20261130T132308Z-cloudformation-cloudwatch-sns-sqs-cdk-deployed-alarm-check-is-blocked-the-aws.md, 20261130T144759Z-cloudformation-dynamodb-lambda-cloudformation-iam-21-further-cdk-checks-none-carried.md.

Traces: cloudformation__cloudwatch.cdk-deploy-composite-alarm-and-rule-requires-both-children-in-alarm, cloudformation__cloudwatch.cdk-deploy-composite-alarm-or-rule-reflects-either-child-alarm.

## Evidence
cdk-deploy-composite-alarm-and-rule-requires-both-children-in-alarm (run -> _bootstrap):
AssertionError: `cdk bootstrap` exited 1; output tail '... deploymentErrorCode: 'IAMRole:NotFound' } Resource updates failed: <toolkit-stack>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)  Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)'

cdk-deploy-composite-alarm-or-rule-reflects-either-child-alarm (run -> _bootstrap): identical failure, same policy ARN, same 404/NotFound.

Expected: AttachRolePolicy(RoleName=<toolkit DeploymentActionRole>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body; the AWS::IAM::Role resource reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Actual: HTTP 404, error code NoSuchEntity, message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'

Message anatomy: fixed text 'Policy ' + <PolicyArn from the request> + ' does not exist or is not attachable.'. The toolkit stack name, account, region, request id and request token in the recorded tail are per-run values and are not part of the requirement.

## Steps to Reproduce
1. iam.create_role(RoleName='r', AssumeRolePolicyDocument=<any trust policy>).
2. iam.attach_role_policy(RoleName='r', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty body.
   Actual: HTTP 404, Code 'NoSuchEntity', Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. iam.list_policies(Scope='AWS') / iam.get_policy(PolicyArn=<same arn>) — the policy is absent from the AWS-managed catalog.
4. Run `cdk bootstrap aws://<account>/<region>` with --toolkit-stack-name <name>: the environment fails bootstrapping with DeploymentError on DeploymentActionRole (deploymentErrorCode 'IAMRole:NotFound') and the CLI exits 1, so the composite-alarm stack is never deployed.

Or replay the check ids in trace_ids.
