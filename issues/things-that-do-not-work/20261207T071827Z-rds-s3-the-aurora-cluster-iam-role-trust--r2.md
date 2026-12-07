Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
Issue-Key: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative|_assert_add_role_never_accepted#13|Timeout|assert code == "InvalidParameterValue", f"expected InvalidParameterValue for a mistrusted role, got {code}: {exc}"
Issue-Commit: 21a7105370fa398ee1c6cf607ea4d47e05141aab

# rds__s3: the Aurora cluster IAM-role-trust scenario still reaches no verdict — AddRoleToDBCluster's accept/refuse split on the role's trust policy is never observable

> _Note: this issue was identified against the code base at commit `21a7105370fa398ee1c6cf607ea4d47e05141aab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddRoleToDBCluster

## Description
One net-new root cause. The replay report lists this check under `### rds__s3` and marks it neither ALREADY FILED nor OWNED by any open issue. The previously-resolved issue `20261205T060637Z-rds-s3-the-aurora-cluster-iam-role-trust.md` carried this same check id and was closed as fixed; the check still reaches no verdict, so whatever that fix changed did not make the path settle. The failure is a timeout, not a refusal, so this is not worded as a REOPENS of a refused call.

Cause 1 of 1: the whole AddRoleToDBCluster trust-policy scenario on a CloudFormation-deployed Aurora PostgreSQL cluster never reaches any assertion. The check is killed at the harness cap with no RDS answer to quote, so neither the accept of a correctly-trusted role nor the terminal refusal of a mistrusted one is observable.

AWS: Smithy (com.amazonaws.rds#AmazonRDSv19) models `AddRoleToDBCluster(DBClusterIdentifier @required, RoleArn @required — IAMRoleArn, @length 20..2048, @pattern ^arn:aws[a-z-]*:iam::[0-9]*:role/.*$, FeatureName)` with an empty output and modeled errors DBClusterNotFoundFault (404), DBClusterRoleAlreadyExists (400), DBClusterRoleQuotaExceeded (400), InvalidDBClusterStateFault (400). On AWS the call accepts a role whose AssumeRolePolicyDocument trusts the `rds.amazonaws.com` service principal: the association then appears in DescribeDBClusters' `AssociatedRoles` for that cluster and its `Status` settles to `ACTIVE`. A role carrying the identical S3 permissions policy but an AssumeRolePolicyDocument trusting `ec2.amazonaws.com` is refused 400 on every attempt — the refusal is terminal, not a propagation delay — and never appears in `AssociatedRoles`. The refusal code `InvalidParameterValue` is recorded behavior only (it is not in the operation's modeled error list; it is RDS's query-protocol common parameter-validation code, and the check asserts exactly `code == "InvalidParameterValue"`). The message's fixed text is AWS's parameter-validation sentence for an IAM role that the service cannot assume; its variable parts are the role ARN from the request and the feature name (`s3Import`) from the request — no value from any single run is part of the requirement.

Emulator: `Error: Check timed out after 60.0s`. No RDS answer is produced at all. The critical path, in order, is: a CloudFormation deploy of an S3 bucket, two IAM roles with identical S3 policies but different trust policies, and an Aurora PostgreSQL DB cluster (the check allows 900 s); then AddRoleToDBCluster retried until accepted for the rds.amazonaws.com-trusting role; then a poll of that association's `Status` until `ACTIVE` (up to 600 s); then a sustained re-attempt loop proving the ec2.amazonaws.com-trusting role is never accepted (a hold of at least 120 s, or 3x the measured good-role propagation lag); then a DescribeDBClusters read of `AssociatedRoles`. Note that the mandatory hold window means this check needs more than 60 s of wall clock even against real AWS, so the 60 s figure is the harness cap and not itself a requirement — but on an emulator every settling step before that hold should be immediate, and the report gives no evidence that any of them settled. Hypothesis: the Aurora PostgreSQL DB cluster never reaches `available` (so the stack never settles), or the role association never leaves its pending state so the `ACTIVE` poll never returns. A fixer should first confirm which of those two settles and which does not.

Why: a client cannot use S3 import/export on an Aurora cluster at all on this emulator, and — worse for an emulator that is meant to catch over-permissive code — the single guard that stops a role with the wrong trust policy from being attached to a cluster is never exercised. Code that relies on RDS refusing a mistrusted role gets no signal in either direction.

Fix: whichever component on that path does not settle — the Aurora DB cluster lifecycle (the cluster must become `available` so the CloudFormation stack reaches CREATE_COMPLETE) and the AddRoleToDBCluster handler and its state (the association must be recorded, surfaced in DescribeDBClusters.AssociatedRoles, and advanced to `Status: ACTIVE` for a role trusting rds.amazonaws.com; and must be refused 400 InvalidParameterValue, with no association recorded, for a role that does not).

Related open issues that do NOT carry this check's replay key: 20261204T225048Z-rds-s3-the-whole-rds-snapshot-export-to.md and 20261205T200624Z-rds-s3-startexporttask-against-a-bucket-the-export--r2.md (the same never-settles shape, but for the snapshot-export chain).

Traces: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.

## Evidence
Replay of simparity-behavioral-aws-v1 against this checkout. Report heading `### rds__s3`; of the ten failing checks under it, this is the only one marked neither ALREADY FILED nor OWNED (the other nine are owned by the snapshot-export issues):

  #### [mismatch] rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
  Error: Check timed out after 60.0s

The check's own contract, from its docstring: "Of two CFN-created roles with the same S3 policy, AddRoleToDBCluster(s3Import) on an Aurora PostgreSQL cluster accepts the one trusting rds.amazonaws.com, which settles ACTIVE, and refuses the one trusting ec2.amazonaws.com with InvalidParameterValue on every retry for at least 3x the good role's propagation lag."

Expected (AWS):
- The CloudFormation stack (S3 bucket + GoodTrustRole trusting rds.amazonaws.com + bad role trusting ec2.amazonaws.com + Aurora PostgreSQL cluster) reaches CREATE_COMPLETE.
- AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<rds-trusting role>, FeatureName="s3Import") is accepted (HTTP 200, empty output).
- DescribeDBClusters(<cluster>).AssociatedRoles contains that RoleArn with Status 'ACTIVE'.
- AddRoleToDBCluster with the ec2.amazonaws.com-trusting role is refused HTTP 400 with error code 'InvalidParameterValue' on EVERY attempt across the whole hold window — the refusal is terminal, never a transient that later succeeds.
- DescribeDBClusters(<cluster>).AssociatedRoles does not contain the mistrusted role's ARN.

Actual (emulator):
- No answer to quote. The check is cut off with 'Check timed out after 60.0s' before any of the above is observable; no status code, no error code and no error message is produced for either the accept or the refuse leg.

Per-run values that are NOT part of the requirement: the generated cluster identifier, the two generated role names and ARNs, the generated master password, the generated bucket name, the measured propagation latency, and the 60 s cap figure itself.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. CreateStack with a template containing: an S3 bucket; an IAM role whose AssumeRolePolicyDocument trusts Service `rds.amazonaws.com`; a second IAM role with the IDENTICAL S3 import/export permissions policy whose AssumeRolePolicyDocument trusts Service `ec2.amazonaws.com`; and an Aurora PostgreSQL DB cluster. Wait for CREATE_COMPLETE.
3. Call AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<rds.amazonaws.com-trusting role ARN>, FeatureName="s3Import"). It must be accepted.
4. Poll DescribeDBClusters(<cluster>).AssociatedRoles for that RoleArn until its Status is 'ACTIVE'; record the latency.
5. Call AddRoleToDBCluster with the ec2.amazonaws.com-trusting role ARN and FeatureName="s3Import", repeatedly for at least max(120 s, 3x the latency from step 4). Every attempt must be refused HTTP 400 with error code 'InvalidParameterValue'.
6. Read DescribeDBClusters(<cluster>).AssociatedRoles and confirm the mistrusted role's ARN is absent.
7. Today none of steps 2-6 produces an observable answer within the harness budget. Determine which step does not settle (stack CREATE_COMPLETE, or the association reaching ACTIVE) and fix that component.
8. Re-replay rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative to confirm.
