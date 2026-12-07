Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
Issue-Key: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative|_assert_add_role_never_accepted#13|Timeout|assert code == "InvalidParameterValue", f"expected InvalidParameterValue for a mistrusted role, got {code}: {exc}"
Issue-Commit: fc808fe238e62f2da85c9164b611d8dd67b32975

# rds__s3: the Aurora cluster IAM-role-trust check never reaches a verdict — AddRoleToDBCluster's accept/refuse split on the role's trust policy is never observable

> _Note: this issue was identified against the code base at commit `fc808fe238e62f2da85c9164b611d8dd67b32975`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddRoleToDBCluster

## Description
Cause 1 of 1: the whole AddRoleToDBCluster trust-policy scenario on a CloudFormation-deployed Aurora PostgreSQL cluster never reaches an assertion — the check is killed at the harness cap with no service answer to quote, so neither the accept of a correctly-trusted role nor the refusal of a mistrusted one is observable.

AWS: `AddRoleToDBCluster(DBClusterIdentifier, RoleArn, FeatureName="s3Import")` on an Aurora PostgreSQL cluster accepts a role whose `AssumeRolePolicyDocument` trusts the `rds.amazonaws.com` service principal; the association then appears in `DescribeDBClusters`' `AssociatedRoles` and its `Status` settles to `ACTIVE`. A role with the identical S3 permissions policy but an `AssumeRolePolicyDocument` trusting `ec2.amazonaws.com` instead is refused with `InvalidParameterValue` (400) on every attempt — the refusal is terminal, not a propagation delay — and the mistrusted role never appears in `AssociatedRoles`. Recorded behavior for the accept/refuse split and the propagation-lag shape; the error code is taken from the recording.

Emulator: `Check timed out after 60.0s` — the harness budget is spent and no RDS answer is produced. The check's critical path, in order, is: a CloudFormation deploy of the two roles plus the Aurora cluster (the check allows 900 s for it), then `AddRoleToDBCluster` retried until accepted for the good role, then a poll of the role's association `Status` until it is `ACTIVE` (up to 600 s), then a sustained re-attempt loop proving the mistrusted role is never accepted, then a `DescribeDBClusters` read of `AssociatedRoles`. In an emulator none of those should need real provisioning time, so something on that path never settles. Hypothesis: the Aurora PostgreSQL DB cluster never reaches `available` (so the stack never settles), or the role association never leaves its pending state so the `ACTIVE` poll never returns — in either case no verdict on the trust-policy check is reachable. This is the same never-settles shape already recorded for this service pair in open issue 20261204T225048Z-rds-s3-the-whole-rds-snapshot-export-to.md (all eight export checks killed at the per-check cap) and 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md; the replay reports this check as owned by neither.

Why: a client cannot use S3 import/export on an Aurora cluster at all, and — worse for an overly-permissive emulator — the one guard that stops a role with the wrong trust policy from being attached to a cluster is never exercised, so code that depends on RDS rejecting a mistrusted role gets no signal either way.

Fix: whichever of the two components on that path does not settle — the Aurora DB cluster lifecycle (the cluster must become `available` so the CloudFormation stack settles) and the `AddRoleToDBCluster` handler and its state (the association must be recorded, surfaced in `DescribeDBClusters.AssociatedRoles` and advanced to `Status: ACTIVE` for a role trusting `rds.amazonaws.com`, and must be refused 400 `InvalidParameterValue` — with the association never recorded — for a role that does not).

Traces: check id rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator. Report heading `### rds__s3`; this is the only failing check under it that is marked neither ALREADY FILED nor OWNED (the other nine are owned by the snapshot-export issues):

  #### [mismatch] rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
  Error: Check timed out after 60.0s

The check's path and its own assertions: `_deploy_cfn(..., timeout_s=900.0)` of a template with an S3 bucket, a `GoodTrustRole` trusting `rds.amazonaws.com` and a `BadRoleName` role trusting `ec2.amazonaws.com` (identical S3 policies) plus an Aurora PostgreSQL cluster; then `_add_role_until_accepted(rds, cluster_id, good_role_arn, "s3Import")`; then `assert good_status == "ACTIVE"` from `_poll_role_status(..., timeout_s=600.0)`; then `_assert_add_role_never_accepted(rds, cluster_id, bad_role_arn, "s3Import", timeout_s=max(120.0, 3 * good_latency_s))`; then `assert bad_role_arn not in {r["RoleArn"] for r in cluster["AssociatedRoles"]}`.

Expected: the stack settles; AddRoleToDBCluster accepts the rds.amazonaws.com-trusting role and its association reaches Status 'ACTIVE' in DescribeDBClusters.AssociatedRoles; AddRoleToDBCluster refuses the ec2.amazonaws.com-trusting role with 400 InvalidParameterValue on every retry across the whole hold window; and the refused role never appears in AssociatedRoles.
Actual: no answer to quote — the budget is exhausted before any of those is observable. The 60 s figure is the harness cap, not a requirement; the divergence is that nothing on this path settles.

## Steps to Reproduce
1. Deploy a CloudFormation stack with an S3 bucket, an Aurora PostgreSQL DB cluster, and two IAM roles carrying the same S3 import/export permissions policy but different trust policies — one trusting `rds.amazonaws.com`, one trusting `ec2.amazonaws.com`. The stack must settle.
2. Call `AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<rds-trusting role>, FeatureName="s3Import")`. It must be accepted.
3. Poll `DescribeDBClusters(<cluster>).AssociatedRoles` for that RoleArn until its `Status` is `ACTIVE`.
4. Call `AddRoleToDBCluster` with the `ec2.amazonaws.com`-trusting role and the same FeatureName, repeatedly for at least three times the latency measured in step 2. Every attempt must be refused 400 `InvalidParameterValue`.
5. Read `DescribeDBClusters(<cluster>).AssociatedRoles` and confirm the mistrusted role's ARN is absent.
6. Today none of steps 1-5 completes within the harness budget, so no verdict is reachable.
