Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.get-resource-metrics-answers-every-query-whatever-the-token pi.list-available-resource-dimensions-metric-other-than-db-load-rejected pi.list-available-resource-metrics-answers-one-page-whatever-the-token
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.get-resource-metrics-answers-every-query-whatever-the-token|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-dimensions-metric-other-than-db-load-rejected|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-metrics-answers-one-page-whatever-the-token|_source_instance#2|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Commit: f48e98f6758b21b5a004dd4f7e4c8c9ef09ec09c

# pi: the Performance-Insights source DB instance never leaves DBInstanceStatus 'creating', so three PI data-plane/pagination checks never reach a single pi call

> _Note: this issue was identified against the code base at commit `f48e98f6758b21b5a004dd4f7e4c8c9ef09ec09c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
Cause 1 of 1: a MySQL DB instance created with EnablePerformanceInsights=true as the PI source for a `pi` check is reported by DescribeDBInstances as DBInstanceStatus='creating' for the entire provisioning wait and never advances to 'available' (nor to any terminal failure state), so every `pi` check that needs a monitored source instance dies before it issues its first Performance Insights request. Failing checks: pi.get-resource-metrics-answers-every-query-whatever-the-token, pi.list-available-resource-dimensions-metric-other-than-db-load-rejected, pi.list-available-resource-metrics-answers-one-page-whatever-the-token.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model) models DBInstance$DBInstanceStatus as "The current state of this database" and CreateDBInstance is asynchronous: the create returns with the instance in 'creating' and the instance then reaches a terminal state on its own. For a single-AZ db.t3.medium mysql instance with AllocatedStorage=20, StorageType=gp2, BackupRetentionPeriod=0, PubliclyAccessible=false, a VPC security group and a DB subnet group, the terminal state is 'available'; when provisioning cannot complete AWS parks it in a terminal failure state ('failed', 'incompatible-network', 'incompatible-parameters', 'storage-full') rather than leaving it 'creating'. The model says nothing about timing, so the requirement taken from the recorded behavior is only this: the status must leave 'creating' and settle, and a poll-until-available client must terminate. EnablePerformanceInsights=true / PerformanceInsightsRetentionPeriod must then be reflected as PerformanceInsightsEnabled=true on the settled record, and DbiResourceId must be readable — that id is the Identifier every pi operation takes.

Emulator: DescribeDBInstances(DBInstanceIdentifier=<the just-created instance>) answers DBInstanceStatus='creating' on every probe for the whole wait window and the polling loop exits on its deadline with `AssertionError: the source instance was still 'creating' at its deadline`. No failure status is ever reported either, so a client cannot tell "still working" from "will never finish". Note that the same emulator DOES advance an instance created in another shape of the same request to 'available' (the instance in pi.describe-dimension-keys-sorted-by-load-descending reaches 'available' and fails later, at its MySQL connect — see open issue 20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md, which is a DIFFERENT cause and does not cover this one). The requests that stall here differ from that one by omitting DBName and DatabaseInsightsMode and by naming a DB subnet group built from the run network's full subnet set plus an ingress-less VPC security group. Hypothesis: the creating→available advance is conditional on resolving the named DB subnet group / VpcSecurityGroupIds (cf. open issue 20261127T125651Z-ec2-rds-rds-invents-its-own-vpc-and.md), and when that resolution does not succeed the record is simply left in 'creating' instead of being driven to a terminal state.

Why: a client cannot provision an RDS instance it can then use. Every documented RDS usage pattern — the botocore `db_instance_available` waiter, `aws rds wait db-instance-available`, CloudFormation/CDK resource completion, and any poll-until-available loop — blocks forever (or to its own timeout) and then fails, and because no failure status is ever published the client also has no way to surface a diagnosis. Downstream, the whole Performance Insights surface is unreachable from a replay client: GetResourceMetrics, ListAvailableResourceMetrics and ListAvailableResourceDimensions all key off the instance's DbiResourceId, which is only readable from a settled record, so their pagination/NextToken and metric-vocabulary behavior cannot be exercised at all.

Fix: the DB-instance provisioning lifecycle in the rds crate's state — the creating→available advance behind CreateDBInstance and the status projected by DescribeDBInstances — must settle every accepted instance into a terminal status, and must resolve (or refuse at create time, or record a terminal failure status for) a named DBSubnetGroupName/VpcSecurityGroupIds instead of leaving the record in 'creating'. Handlers: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_instance.rs and the describe path that projects DBInstanceStatus, plus the shared instance state they write.

Traces: pi.get-resource-metrics-answers-every-query-whatever-the-token, pi.list-available-resource-dimensions-metric-other-than-db-load-rejected, pi.list-available-resource-metrics-answers-one-page-whatever-the-token (all three fail in the shared `_source_instance` provisioning helper, at the identical assertion).

## Evidence
Expected (AWS): after CreateDBInstance(DBInstanceIdentifier=<name>, Engine='mysql', DBInstanceClass='db.t3.medium', AllocatedStorage=20, StorageType='gp2', MasterUsername='piadmin', BackupRetentionPeriod=0, MultiAZ=false, PubliclyAccessible=false, EnablePerformanceInsights=true, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName=<sng>, VpcSecurityGroupIds=[<sg>]), DescribeDBInstances(DBInstanceIdentifier=<name>) eventually reports DBInstanceStatus='available' with PerformanceInsightsEnabled=true and a readable DbiResourceId; if provisioning cannot complete it reports a terminal failure status instead.

Actual (emulator): DescribeDBInstances reports DBInstanceStatus='creating' on every probe for the whole provisioning window and never any other value. The checks end with:

  [mismatch] pi.get-resource-metrics-answers-every-query-whatever-the-token
    AssertionError: the source instance was still 'creating' at its deadline
  [mismatch] pi.list-available-resource-dimensions-metric-other-than-db-load-rejected
    AssertionError: the source instance was still 'creating' at its deadline
  [mismatch] pi.list-available-resource-metrics-answers-one-page-whatever-the-token
    AssertionError: the source instance was still 'creating' at its deadline

In that message the fixed text is "the source instance was still ... at its deadline" and the variable part is the status the emulator published ('creating'); the status value is what diverges. No pi API call is reached in any of the three checks, so nothing about GetResourceMetrics / ListAvailableResourceMetrics / ListAvailableResourceDimensions fidelity is yet known.

## Steps to Reproduce
1. Create a security group with no ingress in the run's VPC, and a DB subnet group over that VPC's subnets.
2. CreateDBInstance(DBInstanceIdentifier=<name>, DBInstanceClass='db.t3.medium', Engine='mysql', MasterUsername='piadmin', MasterUserPassword=<random>, AllocatedStorage=20, StorageType='gp2', BackupRetentionPeriod=0, MultiAZ=false, PubliclyAccessible=false, EnablePerformanceInsights=true, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName=<sng>, VpcSecurityGroupIds=[<sg>]). Note: do NOT pass DBName or DatabaseInsightsMode — the sibling check that does pass them reaches 'available'.
3. Poll DescribeDBInstances(DBInstanceIdentifier=<name>) with backoff, or run the botocore `db_instance_available` waiter.
4. Observe DBInstanceStatus stays 'creating' indefinitely: it never becomes 'available' and never becomes 'failed'/'incompatible-network'/'incompatible-parameters'/'storage-full'. DbiResourceId can therefore never be used for a pi call.

## Resolution: cause 1 DECLINED — the lifecycle settles; the hypothesis about the placement is pinned false

Closed with no behaviour change, with the PLACEMENT the report fingers now spanned by a test.

The reported stall is not one. An accepted `CreateDBInstance` is answered in the transient
`creating` status and settles on this service's own clock with no call of the caller's but a
report: `services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_instance.rs` stores
the owed transition (`crate::state::provisioning_to(DB_INSTANCE_STATUS_AVAILABLE, …)`, whose due
instant lives on the record so nothing sleeps),
`ComAmazonawsRdsAmazonrdsv19State::settle_due_transitions` materialises at the top of every
handler what the clock already owed, and `DbInstanceRecord::settle` applies it. The status
therefore leaves `creating` a non-zero span after the create and settles on `available`, which is
the whole requirement this report derives from the recording ("the status must leave 'creating'
and settle, and a poll-until-available client must terminate"); the model states no state machine
and no timing for `DBInstance$DBInstanceStatus` ("Specifies the current state of this database").

This report's own hypothesis — that the advance is conditional on resolving the named
`DBSubnetGroupName`/`VpcSecurityGroupIds`, and that the requests differing by omitting `DBName`
and `DatabaseInsightsMode` are held back — is pinned FALSE by the suite added with this report,
`core/router/tests/all/pi_source_instance_placement_does_not_gate_provisioning.rs`: a table over
where the group's subnets come from (the account's own discovered subnet set, subnets the caller
created), what the security group permits (no inbound rule at all, one authorised rule) and which
optional members the create omits (`DBName`, `DatabaseInsightsMode`, `StorageType`,
`PerformanceInsightsRetentionPeriod`), including the recorded row. Every row settles out of
`creating` through reports alone and then reports its placement, `PerformanceInsightsEnabled`,
its retention period and the minted `DbiResourceId` that Performance Insights answers for. The
sibling suites `core/router/tests/all/pi_source_db_instance_reaches_available.rs` and
`core/router/tests/all/pi_source_instance_converges_through_any_report.rs` span the other two
axes of the same rule (the create shape, and the report the client polls with).

What the three replay keys observe is their own wait window, not a status this emulator
withholds, and this is the third time the same three keys have been adjudicated on that finding
(`issues/things-that-now-work/20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md`
cause 1, and `issues/things-that-now-work/20261203T181829Z-pi-the-pi-enabled-mysql-source-instance-the.md`).
Two replay experiments locate it again here: with this service's transition span forced to 0 ms
all three checks pass end to end, and with it at the shipped non-zero span all three fail on
their first probe — they do not probe again. Only a ZERO provisioning span satisfies that single
probe, and a zero span is not the behaviour of the real service (a brand-new DB instance is never
reported available to the first read) and would delete the transient window this emulator's other
suites pin.
