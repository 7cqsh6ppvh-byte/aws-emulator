Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
Issue-Key: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative|_assert_add_role_never_accepted#13|Timeout|assert code == "InvalidParameterValue", f"expected InvalidParameterValue for a mistrusted role, got {code}: {exc}"
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# rds__s3: the CloudFormation RDS-cluster stack whose S3-import role lacks the RDS trust never settles (check times out)

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: a stack that creates an RDS cluster with an S3-import role that does not trust rds.amazonaws.com never reaches a terminal stack state inside the check's 60 s budget.
AWS (recorded behavior only; the check carries no response to compare): CreateStack for an AWS::RDS::DBCluster whose AssociatedRoles name a role without a trust policy for rds.amazonaws.com fails the resource and the stack reaches ROLLBACK_COMPLETE/CREATE_FAILED, with the stack event's ResourceStatusReason naming the role and the missing trust — a terminal state the caller can observe.
Emulator: the check is reported '[mismatch] ... Error: Check timed out after 60.0s' with no response, so the stack (or the AddRoleToDBCluster it performs) stays in a non-terminal state and the negative outcome is never reported. Hypothesis: the role-trust validation is not performed, so the resource neither succeeds nor fails and the stack stays IN_PROGRESS. A related open issue, 20261128T162723Z-rds-s3-the-rollback-reason-for-an-inline.md, covers the rollback *reason* for an inline S3-import role; it does not carry this check.
Why: a client waiting on stack completion hangs instead of being told the deploy failed and why; the negative case is indistinguishable from a slow success.
Fix: the AWS::RDS::DBCluster resource provider's role-trust validation and the terminal failure/rollback it must raise (and the stack-event reason it writes).
Traces: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.

## Evidence
Suite report: '#### [mismatch] rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative' / 'Error: Check timed out after 60.0s' — no stack status or failure reason was produced inside the budget.

## Steps to Reproduce
1. Create an IAM role whose trust policy does NOT include rds.amazonaws.com.
2. CreateStack with an AWS::RDS::DBCluster that lists that role in AssociatedRoles (S3 import feature name).
3. Poll DescribeStacks for a terminal status: the stack does not reach one within 60 s.
