Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.get-resource-metrics-answers-every-query-whatever-the-token pi.list-available-resource-dimensions-metric-other-than-db-load-rejected pi.list-available-resource-metrics-answers-one-page-whatever-the-token
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.get-resource-metrics-answers-every-query-whatever-the-token|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-dimensions-metric-other-than-db-load-rejected|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-metrics-answers-one-page-whatever-the-token|_source_instance#2|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Commit: 3ad5b3e3ddc85bff53615146429421ff593973ab

# pi: the PI-enabled MySQL source instance the Performance Insights fixtures provision never reaches DBInstanceStatus 'available', so three pi checks make no pi call at all

> _Note: this issue was identified against the code base at commit `3ad5b3e3ddc85bff53615146429421ff593973ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
Three behavioral checks listed under the suite heading `### pi` never reach a single Performance Insights call. All three fail identically inside their shared `_source_instance` setup, which creates the PI-enabled MySQL DB instance the check is going to query and then polls DescribeDBInstances until it reports `available`. The status never advances.

This is a DISTINCT root cause from the two pi/rds issues the suite already marks as owning other pi checks:
* `20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md` describes a check that DID get an `available` instance and then could not dial its published endpoint. The three checks here never get an instance out of `creating`, so they never reach an endpoint at all.
* `20261203T030017Z-pi-getdimensionkeydetails-stub.md` covers the unimplemented `GetDimensionKeyDetails` operation (the check `pi.instance-metric-and-dimension-vocabulary-rejected`), which is not involved here.
It is also distinct from, though the same signature as, the open neptune-front-door issue `20261203T073836Z-neptunedata-neptune-db-instance-provisioning-never-reaches-available-describedbinstances.md` (its cause 2): that issue carries service `neptunedata` and the neptune model's instances; this one is the Amazon RDS front door used by the pi fixtures and carries service `pi`, the heading the suite lists these three checks under.

Cause 1 of 1: a created, PI-enabled MySQL DB instance never transitions out of `creating`.
  AWS:      Smithy (services/service-com-amazonaws-rds-amazonrdsv19): `DBInstance$DBInstanceStatus` -> String, documented "The current state of this database." The lifecycle itself is recorded behavior only (the model states no state machine): CreateDBInstance answers with the instance in `creating`, AWS provisions it, and a subsequent DescribeDBInstances reports `available` — minutes for a real instance, and well inside the ~1500 s budget the recording of these checks completed in. An instance that cannot be provisioned instead reaches a terminal state AWS reports (`failed`, `incompatible-parameters`, `incompatible-network`, `storage-full`).
  Emulator: DescribeDBInstances(DBInstanceIdentifier=<name>) keeps answering `DBInstanceStatus == "creating"` for the whole polling window; the instance never reaches `available` and never reaches any terminal failure status either, so the waiter exhausts its budget: `AssertionError: the source instance was still 'creating' at its deadline`. No `pi` request is sent by any of the three checks.
  Why:      A client that follows the documented create-then-wait flow (botocore's `DBInstanceAvailable` waiter, or any poll on DBInstanceStatus) blocks until its own timeout and can never proceed to use the instance. Because the instance is never `available`, its PerformanceInsightsEnabled assertion, its DbiResourceId and its engine endpoint are never usable, so the whole Performance Insights surface that is scoped by a `DbiResourceId` (GetResourceMetrics, ListAvailableResourceMetrics, ListAvailableResourceDimensions) is unreachable for a client that provisions its own source.
  Fix:      The DB-instance lifecycle in the RDS state store and the handler that admits the record — `services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_instance.rs` (which stores `status = DB_INSTANCE_STATUS_CREATING` with a `pending_status`/`ready_at` pair) together with `ComAmazonawsRdsAmazonrdsv19State::settle_due_transitions` / `DbInstanceRecord::settle` in `services/service-com-amazonaws-rds-amazonrdsv19/src/state.rs`, which DescribeDBInstances calls at the top of its handler. The owed `creating` -> `available` transition must actually become due and be materialised for this create shape (standalone mysql instance, EnablePerformanceInsights=true, PerformanceInsightsRetentionPeriod=7, placed in a caller-created DBSubnetGroup with VpcSecurityGroupIds), so a describe observes the terminal status within a client-sized wait.
  Traces:   pi.get-resource-metrics-answers-every-query-whatever-the-token, pi.list-available-resource-dimensions-metric-other-than-db-load-rejected, pi.list-available-resource-metrics-answers-one-page-whatever-the-token.

Attribution note: the suite lists all three checks under `### pi`, so this issue carries service `pi`; the diverging calls are the Amazon RDS control-plane operations CreateDBInstance / DescribeDBInstances that the pi fixtures use to stand up their source.

## Evidence
Suite run: pi 25/30 (83%), 5 failed. Two of the five are already covered (one OWNED by the endpoint-unreachable issue, one ALREADY FILED against the GetDimensionKeyDetails stub); the three below are this issue.

Expected (AWS): after CreateDBInstance(Engine='mysql', DBInstanceClass='db.t3.medium', AllocatedStorage=20, StorageType='gp2', BackupRetentionPeriod=0, MultiAZ=False, PubliclyAccessible=False, EnablePerformanceInsights=True, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName=<group>, VpcSecurityGroupIds=[<sg>]), repeated DescribeDBInstances(DBInstanceIdentifier=<name>) reports DBInstanceStatus 'creating' and then 'available', with PerformanceInsightsEnabled=true and a DbiResourceId the pi operations accept as Identifier.

Actual (emulator): DBInstanceStatus stays 'creating' for the entire polling window and the waiter raises at its deadline:

  [mismatch] pi.get-resource-metrics-answers-every-query-whatever-the-token
    check_pi_get_resource_metrics_answers_every_query_whatever_the_token.py, line 20, in run
      dbi = _source_instance(ctx)
    check_pi_get_resource_metrics_answers_every_query_whatever_the_token.py, line 122, in _source_instance
      raise AssertionError(f"the source instance was still {state!r} at its deadline")
    AssertionError: the source instance was still 'creating' at its deadline

  [mismatch] pi.list-available-resource-dimensions-metric-other-than-db-load-rejected
    check_pi_list_available_resource_dimensions_metric_other_than_db_load_rejected.py, line 40, in run -> line 138, in _source_instance
    AssertionError: the source instance was still 'creating' at its deadline

  [mismatch] pi.list-available-resource-metrics-answers-one-page-whatever-the-token
    check_pi_list_available_resource_metrics_answers_one_page_whatever_the_token.py, line 28, in run -> line 131, in _source_instance
    AssertionError: the source instance was still 'creating' at its deadline

No pi request is issued in any of the three, so these failures say nothing about the fidelity of GetResourceMetrics / ListAvailableResourceMetrics / ListAvailableResourceDimensions themselves — the divergence is the control-plane provisioning status. The assertion sentence above is the check's own text, not AWS's; the requirement is the DBInstanceStatus value ('creating' then 'available'). The generated instance/subnet-group/security-group names (sim2real-pi-src-*), the DbiResourceId, hosts and ports are per-run values and are not part of the requirement.

Corroborating emulator code read while clustering (citations only, not a patch): create_db_instance.rs stores `status: DB_INSTANCE_STATUS_CREATING` with `pending_status: Some(provisioning)` and `ready_at` from `crate::state::provisioning_to(DB_INSTANCE_STATUS_AVAILABLE, None)`, and describe_db_instances.rs calls `store.settle_due_transitions(&region)` before reporting — yet the replayed describes never observe `available`.

## Steps to Reproduce
1. Against the emulator, create the supporting network objects: ec2.create_security_group(GroupName=<name>-nsg, VpcId=<account vpc>) and rds.create_db_subnet_group(DBSubnetGroupName=<name>-sng, SubnetIds=[<private subnets>]).
2. rds.create_db_instance(DBInstanceIdentifier=<name>, DBInstanceClass='db.t3.medium', Engine='mysql', MasterUsername='piadmin', MasterUserPassword=<secret>, AllocatedStorage=20, StorageType='gp2', BackupRetentionPeriod=0, MultiAZ=False, PubliclyAccessible=False, EnablePerformanceInsights=True, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName=<name>-sng, VpcSecurityGroupIds=[<sg>]).
3. Poll rds.describe_db_instances(DBInstanceIdentifier=<name>)['DBInstances'][0]['DBInstanceStatus'] with a backoff up to 30 s between reads.
   -> Observe 'creating' on every read; it never becomes 'available' and never reaches a terminal failure status.
4. Because step 3 never completes, the instance's PerformanceInsightsEnabled / DbiResourceId are never read and no pi.GetResourceMetrics, pi.ListAvailableResourceMetrics or pi.ListAvailableResourceDimensions call is ever made.
5. Re-replay the three checks in trace_ids to confirm the fix: each must get past _source_instance and then exercise its pi assertions.

## Resolution: cause 1 DECLINED — the lifecycle converges; the three waits never observe it

Closed WITHOUT a behaviour change, because the reported defect is not one, and this cause has
already been adjudicated for these same three replay keys: it is Cause 1 of
`issues/things-that-now-work/20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md`,
which declined it on the analysis below, and it is the symptom
`issues/things-that-now-work/20261203T030017Z-pi-getresourcemetrics-listavailableresourcedimensions-and-listavailableresourcemetrics-page-their-answers.md`
deliberately did not re-file. The same analysis closed
`issues/things-that-now-work/20261127T094259Z-neptunedata-a-neptune-writer-db-instance-never-reaches-dbinstancestatus.md`,
whose checks wait on this same status.

An accepted `CreateDBInstance` is answered in the transient `creating` status and converges to
`available` on the service's own clock, with no call of the caller's but a report:
`services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_instance.rs` stores the owed
transition (`crate::state::provisioning_to(DB_INSTANCE_STATUS_AVAILABLE, …)` with its due
instant on the record, so nothing sleeps),
`ComAmazonawsRdsAmazonrdsv19State::settle_due_transitions` materialises at the top of every
handler what the clock already owed, and `DbInstanceRecord::settle` applies it. Nothing about
this create shape gates it: the subnet group, the VPC security group, `StorageType`,
`EnablePerformanceInsights` and `PerformanceInsightsRetentionPeriod` are settings of the
instance, not inputs to the transition.

That is pinned end to end over the recorded flow — an Amazon EC2 VPC, its subnets and a
security group, a caller-created DB subnet group, then the PI-enabled instance — by
`core/router/tests/all/pi_source_db_instance_reaches_available.rs` (a table over the create
shapes, including the recorded `gp2` + retention 7 mysql one) and, added with this report, by
`core/router/tests/all/pi_source_instance_converges_through_any_report.rs`, which spans the
REPORT the client polls with: a describe by identifier, one scoped by `db-instance-id`, one
scoped by `dbi-resource-id`, and the region-wide report all settle the same owed transition,
after which the settled instance keeps its minted `DbiResourceId` and the three Performance
Insights reads these checks were going to make (`GetResourceMetrics`,
`ListAvailableResourceMetrics`, `ListAvailableResourceDimensions`) are served for it.

The three replay keys fail on their own wait window, not on a status the emulator withholds.
Each check computes that window as the lesser of its ~1500 s ceiling and its own remaining
per-CHECK budget less a reserve (600 s for these three), and the second term is what runs out:
with the emulator's transition span charged at 300 ms all three read `creating`, while with it
forced to 0 ms all three got past the wait — they do not poll again. Only a ZERO provisioning
span would satisfy their single poll, which is not AWS behaviour (a new DB instance is never
reported available to the first read) and would delete the transient window this emulator's
other suites pin. Sibling pi checks of the same suite that reach their wait with budget to
spare do observe `available`: `pi.describe-dimension-keys-sorted-by-load-descending`, in the
very run this report quotes, got its instance to `available` and failed later, at the data-plane
connect owned by
`issues/things-that-do-not-work/20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md`.
The pagination divergence the three would have met next has since been fixed, so their own
window is all that stands between them and a verdict.
