Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: backup__kms__s3.refarch-bkp-e2e-review-backup-plan-cross-region-lifecycle
Issue-Key: backup__kms__s3.refarch-bkp-e2e-review-backup-plan-cross-region-lifecycle|phase#3|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: 3f901d4c6cdebd5abd4f39dc482271a17adaf180

# backup__kms__s3: the CloudFormation Backup estate rolls back — AWS::IAM::Role with the published AWS-managed Backup policy ARNs in ManagedPolicyArns cannot be provisioned, so the stack reaches ROLLBACK_COMPLETE instead of CREATE_COMPLETE

> _Note: this issue was identified against the code base at commit `3f901d4c6cdebd5abd4f39dc482271a17adaf180`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in the one surviving failing check under the suite's `### backup__kms__s3` heading. (The failing resource is served by CloudFormation and the IAM control plane, but the suite lists the check under `backup__kms__s3`, so the issue carries that token; the component to fix lives in the IAM AWS-managed-policy catalog and the CloudFormation AWS::IAM::Role resource handler that resolves ManagedPolicyArns against it.)

Cause 1 of 1: a CreateStack of a Backup reference estate whose template declares an `AWS::IAM::Role` with `ManagedPolicyArns: [arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup, arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup]` cannot be provisioned: the stack settles at `ROLLBACK_COMPLETE`, so the vault/plan/selection/bucket outputs never exist and every downstream review assertion is unreachable.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing, attachable policy; its modeled errors are InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). `NoSuchEntity` with the message `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` ... ` does not exist or is not attachable.`, the request's `PolicyArn` being its only variable part — is reserved for an ARN that resolves to NO policy. Both `arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup` and `arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup` ARE policies AWS publishes in the `aws` namespace, so in AWS each attach returns 200 and the role provisions. Stack level: recorded behavior only — the recording shows CreateStack of this template settling at `CREATE_COMPLETE` with Outputs BucketName/BackupVaultName/BackupPlanId/RuleName/BackupRoleArn present, after which GetBackupPlan reports one rule (480/10080 service-default windows) and DescribeBackupVault reports the AWS-managed `alias/aws/backup` key.

Emulator: DescribeStacks polls the stack to the terminal state `ROLLBACK_COMPLETE` (never CREATE_COMPLETE), so DescribeStacks returns no Outputs and the check aborts in its deploy phase. Hypothesis: the failing resource is the template's `BackupRole` (AWS::IAM::Role), because the emulator's IAM AWS-managed-policy catalog does not contain these two Backup policies — the three sibling checks under the same `### backup__kms__s3` heading make exactly that attach DIRECTLY and are refused HTTP 404 `NoSuchEntity` `Policy arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup does not exist or is not attachable.` (those three are OWNED by open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md, which carries the key iam|AttachRolePolicy|NoSuchEntity but does NOT carry this check's replay key and says nothing about the CloudFormation path or about a stack rollback). The related catalog gap for a different operation is open issue 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md (SimulatePrincipalPolicy 501 on an uncatalogued managed policy); neither covers a template-driven role that fails the whole stack.

Why: any template or CDK app that gives a service role its AWS-managed policies by ARN — the documented, standard way to grant AWS Backup its permissions — cannot be deployed at all. The client sees a whole-stack rollback rather than the real cause, and the one actionable signal AWS would give (a resource-level failure naming the policy ARN) is the thing a correct template should never produce, because the ARN is real and attachable.

Fix: the IAM AWS-managed-policy catalog that the attach path resolves against (it must contain the published `aws`-namespace policies, including `AWSBackupServiceRolePolicyForS3Backup` at the root path and `AWSBackupServiceRolePolicyForBackup` under `/service-role/`), plus the CloudFormation `AWS::IAM::Role` resource handler that resolves `ManagedPolicyArns` through it and must not fail a conforming role; the handler must also distinguish "no such policy in the aws namespace" (404 NoSuchEntity) from "present in the namespace but absent from the emulator's document store".

Traces: backup__kms__s3.refarch-bkp-e2e-review-backup-plan-cross-region-lifecycle (deploy phase), with backup__kms__s3.refarch-bkp-conditions-selection-round-trips-alongside-resources / refarch-bkp-plan-deletion-rejected-while-selection-exists / refarch-bkp-selection-with-nonexistent-role-rejected as the direct-call evidence of the same catalog gap (already owned elsewhere, listed here only as evidence).

## Evidence
From one replay of the behavioral suite.

[mismatch] backup__kms__s3.refarch-bkp-e2e-review-backup-plan-cross-region-lifecycle
  AssertionError: [phase 1/4 deploy] stack sim2real-bkp-e2e-<unique> reached 'ROLLBACK_COMPLETE', not CREATE_COMPLETE -- read its stack events for the resource that failed

Expected (AWS): CreateStack(TemplateBody=<the cfn-backup-plan-s3 template>, Parameters=[NamePrefix=<prefix>], Capabilities=[CAPABILITY_NAMED_IAM]) settles at StackStatus 'CREATE_COMPLETE'; DescribeStacks then returns Outputs BucketName/BackupVaultName/BackupPlanId/RuleName/BackupRoleArn. Each AttachRolePolicy the AWS::IAM::Role implies returns HTTP 200 with an empty body.

Actual (emulator): StackStatus 'ROLLBACK_COMPLETE'; no Outputs.

The same template's two policy ARNs are refused directly in the sibling checks of this service:
  botocore.errorfactory.NoSuchEntityException: An error occurred (NoSuchEntity) when calling the AttachRolePolicy operation: Policy arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup does not exist or is not attachable.
HTTP 404, error code 'NoSuchEntity', message fixed text 'Policy ' + <the request's PolicyArn> + ' does not exist or is not attachable.' — AWS's wording for a genuinely absent policy, raised here for a published one.

Stack name, NamePrefix and role name are per-run (ctx.unique_name) and are not part of the requirement; the two managed-policy ARNs are fixed by the template.

## Steps to Reproduce
1. iam.CreateRole(RoleName=<any>, AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'backup.amazonaws.com'},Action:'sts:AssumeRole'}]}) — succeeds.
2. iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies then lists it. Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup does not exist or is not attachable.' Same for 'arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup'.
3. cloudformation.CreateStack(StackName='sim2real-bkp-e2e-<unique>', TemplateBody=<the check's deployments/cfn-backup-plan-s3/template.json: S3 bucket (versioned, AES256, tagged daily-backup), AWS::Backup::BackupVault, AWS::IAM::Role with ManagedPolicyArns=[arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup, arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup], AWS::Backup::BackupPlan, AWS::Backup::BackupSelection>, Parameters=[{NamePrefix,<prefix>}], Capabilities=['CAPABILITY_NAMED_IAM']).
4. Poll cloudformation.DescribeStacks(StackName=<stack>) to a terminal state.
   Expected: 'CREATE_COMPLETE' with the five Outputs. Observed: 'ROLLBACK_COMPLETE', no Outputs.
5. Equivalently, replay backup__kms__s3.refarch-bkp-e2e-review-backup-plan-cross-region-lifecycle: it aborts in phase 1/4 (deploy) and never reaches the solve/cleanup/destroy phases.
