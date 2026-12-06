Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.get-resource-metrics-answers-every-query-whatever-the-token pi.list-available-resource-metrics-answers-one-page-whatever-the-token pi.list-available-resource-dimensions-metric-other-than-db-load-rejected
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.get-resource-metrics-answers-every-query-whatever-the-token|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-metrics-answers-one-page-whatever-the-token|_source_instance#2|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-dimensions-metric-other-than-db-load-rejected|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Commit: 061b7a390e1114d905b1eabda12bfc9db4acb17a

# pi: the PI source DB instance never leaves DBInstanceStatus 'creating', so three Performance Insights checks never reach their first pi call

> _Note: this issue was identified against the code base at commit `061b7a390e1114d905b1eabda12bfc9db4acb17a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBInstance

## Description
Cause 1 of 1: a Performance Insights-enabled MySQL DB instance created with `EnablePerformanceInsights=true`, `PerformanceInsightsRetentionPeriod=7`, no `DBName`, no `DatabaseInsightsMode`, a DB subnet group over the run's subnets and an ingress-less VPC security group stays in `DBInstanceStatus='creating'` for the whole provisioning budget of the check. Three pi checks build their source instance through exactly this helper (`_source_instance`), so none of them ever issues the Performance Insights call under test (`GetResourceMetrics`, `ListAvailableResourceMetrics`, `ListAvailableResourceDimensions`) — all three abort in setup.

AWS: Smithy `CreateDBInstance` (RDS, com-amazonaws-rds-amazonrdsv19) accepts `EnablePerformanceInsights` and `PerformanceInsightsRetentionPeriod`, whose documented Valid Values are `7`, month*31 for month 1-23, and `731`, with `Default: 7 days` — so `7` is accepted and provisioning proceeds. `DBName` is optional for the `mysql` engine, and `DatabaseInsightsMode` is optional (standard by default). After an accepted CreateDBInstance, the instance reported by `DescribeDBInstances` advances `DBInstance$DBInstanceStatus` from `creating` through to `available` — this is precisely the transition the service's own modeled `db_instance_available` waiter polls for — and once available the instance reports `PerformanceInsightsEnabled: true` and a `DbiResourceId` that Performance Insights accepts as `Identifier`.

Emulator: `DescribeDBInstances(DBInstanceIdentifier=<id>)` reports `DBInstanceStatus='creating'` on every poll until the check's provisioning deadline, which then raises `AssertionError: the source instance was still 'creating' at its deadline`. The instance is never rejected (no `failed`, `incompatible-parameters`, `incompatible-network` or `storage-full` state and no error from CreateDBInstance) and it never becomes `available`, so the state machine neither completes nor fails — it stalls. This is configuration-dependent rather than a flat inability to provision: in the same suite run, `pi.describe-dimension-keys-sorted-by-load-descending` creates a MySQL PI instance that DOES reach `available` (it proceeds all the way to its MySQL connect), and that instance differs only in carrying `DBName`, `DatabaseInsightsMode='advanced'`, `PerformanceInsightsRetentionPeriod=465`, private-only subnets and a security group with an authorized ingress rule. Hypothesis: the provisioning path that flips `creating`->`available` is gated on something the stalled configuration does not supply (a `DBName`/initial database, an explicit `DatabaseInsightsMode`, or a security group with an ingress rule), and when that gate is not satisfied the record is left in `creating` with no terminal failure instead of completing.

Why: a client that does the normal thing — create a DB instance, then wait for `available` before using it — hangs forever against this emulator for this ordinary PI-enabled MySQL configuration. Every modeled RDS waiter, every CloudFormation-style poll loop and every Performance Insights workflow that needs a `DbiResourceId` from an available instance is blocked, and because no terminal failure state is ever published the client cannot even distinguish a slow create from a broken one. The three Performance Insights operations those checks grade are left completely ungraded.

Fix: the DB-instance provisioning/lifecycle transition in the RDS service's state (the code that advances `DBInstanceStatus` out of `creating` after `CreateDBInstance` is accepted) — it must reach `available` for a PI-enabled mysql instance created without `DBName` and without `DatabaseInsightsMode`, or publish one of the modeled terminal failure states with a reason instead of stalling. `PerformanceInsightsEnabled` and `DbiResourceId` must be populated on the resulting available instance.

Traces: pi.get-resource-metrics-answers-every-query-whatever-the-token, pi.list-available-resource-metrics-answers-one-page-whatever-the-token, pi.list-available-resource-dimensions-metric-other-than-db-load-rejected.

Note: this is NOT the cause already carried by the open issue 20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md. That issue is about an instance that DOES reach `available` and whose published `Endpoint.Address`/`Port` then refuses a connection from the replay client; here the instance never reaches `available` at all and no endpoint is ever read.

## Evidence
Check pi.get-resource-metrics-answers-every-query-whatever-the-token:
  File "check_pi_get_resource_metrics_answers_every_query_whatever_the_token.py", line 20, in run
    dbi = _source_instance(ctx)
  File "...", line 122, in _source_instance
    raise AssertionError(f"the source instance was still {state!r} at its deadline")
  AssertionError: the source instance was still 'creating' at its deadline

Check pi.list-available-resource-metrics-answers-one-page-whatever-the-token:
  AssertionError: the source instance was still 'creating' at its deadline (line 131, _source_instance)

Check pi.list-available-resource-dimensions-metric-other-than-db-load-rejected:
  AssertionError: the source instance was still 'creating' at its deadline (line 138, _source_instance)

Expected (AWS): after the accepted CreateDBInstance, DescribeDBInstances advances DBInstanceStatus creating -> available (optionally through backing-up/modifying), and the available record carries PerformanceInsightsEnabled=true and a DbiResourceId; a failure instead publishes one of the terminal states 'failed' / 'incompatible-parameters' / 'incompatible-network' / 'storage-full'.

Actual (emulator): DBInstanceStatus is 'creating' on every poll for the entire provisioning budget; no terminal state and no error is ever published, so the setup aborts and the pi operation under test is never called.

Contrast inside the same run: pi.describe-dimension-keys-sorted-by-load-descending creates a PI-enabled mysql instance (with DBName, DatabaseInsightsMode='advanced', PerformanceInsightsRetentionPeriod=465, private subnets, security group with ingress) and its db_instance_available waiter DOES succeed — that check fails later, at its MySQL connect.

Model citation: Smithy CreateDBInstanceMessage$PerformanceInsightsRetentionPeriod — "Valid Values: 7; month*31 where month is 1-23; 731. Default: 7 days. If you specify a retention period that isn't valid, such as 94, Amazon RDS returns an error." The value 7 used by the stalled checks is valid, so AWS provisions rather than stalling or rejecting.

## Steps to Reproduce
1. ec2.CreateSecurityGroup(GroupName='<name>-nsg', Description='...', VpcId=<run vpc>) — create NO ingress rule on it.
2. rds.CreateDBSubnetGroup(DBSubnetGroupName='<name>-sng', SubnetIds=<all run subnet ids>).
3. rds.CreateDBInstance(DBInstanceIdentifier='<name>', DBInstanceClass='db.t3.medium', Engine='mysql', MasterUsername='piadmin', MasterUserPassword=<random>, AllocatedStorage=20, StorageType='gp2', BackupRetentionPeriod=0, MultiAZ=false, PubliclyAccessible=false, EnablePerformanceInsights=true, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName='<name>-sng', VpcSecurityGroupIds=['<sg id>']) — note: no DBName and no DatabaseInsightsMode.
4. Poll rds.DescribeDBInstances(DBInstanceIdentifier='<name>') every 2 s and read DBInstances[0].DBInstanceStatus.
5. Observe 'creating' on every poll, with no transition to 'available' and no terminal failure state, until the poll budget expires. On AWS the instance reaches 'available' and reports PerformanceInsightsEnabled=true plus a DbiResourceId usable as the pi Identifier.
6. For the contrast, repeat step 3 with DBName set, DatabaseInsightsMode='advanced', PerformanceInsightsRetentionPeriod=465, private-only subnets and a security group carrying an ingress rule for port 3306 — that instance does reach 'available'.
