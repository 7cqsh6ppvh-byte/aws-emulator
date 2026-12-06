Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sns__sqs.cfn-independent-branches-provision-concurrently-and-tear-down-in-reverse
Issue-Key: cloudformation__sns__sqs.cfn-independent-branches-provision-concurrently-and-tear-down-in-reverse|run#50|AssertionError|assert overlap_delete >= 0.0, (
Issue-Commit: 7518cd54f744d5cd828da288b5bef99773186ba2

# cloudformation__sns__sqs: a stack delete tears down independent branches serially — the two branches' DELETE_IN_PROGRESS/DELETE_COMPLETE windows never overlap

> _Note: this issue was identified against the code base at commit `7518cd54f744d5cd828da288b5bef99773186ba2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStack

## Description
Cause 1 of 1: on DeleteStack, CloudFormation's resource scheduler in this emulator processes resources that have no dependency relationship to each other one after another, so two independent branches of a diamond template are never in flight at the same time. The create side of the same scenario passes (the branch heads are observed CREATE_IN_PROGRESS concurrently and the reverse-topological delete ORDER is respected); only the delete-side concurrency diverges.

AWS: the Smithy model describes the observables but not the scheduling — DeleteStack (StackName required; returns 200, no body) and DescribeStackEvents, whose StackEvent carries LogicalResourceId, ResourceStatus (DELETE_IN_PROGRESS, DELETE_COMPLETE), ResourceStatusReason and Timestamp, which is how the lifecycle window of each resource is observed. The scheduling itself is documented AWS behavior, not modeled: CloudFormation walks the dependency graph and operates on resources in parallel wherever the graph does not order them, deleting in reverse topological order. For this template (GateA->QueueA->SubA and GateB->QueueB->SubB joining at one QueuePolicy) that means: JoinPolicy is deleted first, then BOTH branches are deleted concurrently, so QueueA's and QueueB's [DELETE_IN_PROGRESS, DELETE_COMPLETE] intervals as reported by DescribeStackEvents intersect (intersection length >= 0). Each resource's delete also takes real, observable time, so the stamps are distinct per resource at millisecond granularity, not adjacent microseconds.
Emulator: the two branches are deleted strictly one after the other and each delete occupies a sub-microsecond window, so the intervals are disjoint. Replay: `AssertionError: QueueA and QueueB delete intervals did not overlap (-0.000s): delstart={'QueueA': 1796596617.579999, 'QueueB': 1796596617.579997} deldone={'QueueA': 1796596617.58, 'QueueB': 1796596617.579998}` — i.e. QueueB's whole delete window closed before QueueA's opened. (Those epoch values are one run's clock and are not a requirement; the requirement is that the two independent windows intersect and that each resource's stamps come from the delete actually being performed, not from one synchronous sweep stamping consecutive microseconds.)
Why: a client that reads DescribeStackEvents to reason about teardown — deletion progress bars, parallelism/throughput estimates, or any tool that infers the dependency graph from which resources were in flight together — sees a graph the template does not have: the emulator's event stream makes two independent branches look dependent on one another. Teardown duration modelling is likewise wrong, because a serial sweep cannot reproduce the overlap AWS exhibits, and a stack whose delete really is serialized on AWS (a chain) cannot be distinguished from one that is not.
Fix: the CloudFormation delete scheduler and the stack-event stamping around it — the resource-graph walk that drives DeleteStack must dispatch every ready resource of the reverse-topological frontier together rather than iterating the frontier one resource at a time, and each resource's DELETE_IN_PROGRESS/DELETE_COMPLETE events must be stamped when that resource's delete actually starts and finishes.
Traces: cloudformation__sns__sqs.cfn-independent-branches-provision-concurrently-and-tear-down-in-reverse (assertion 10, "the two independent branches were torn down concurrently"). No open issue covers this: the cloudformation__sns__sqs issues in the tracker are about subscription GetAtt/tag surfaces, notification ARNs and nested-stack updates, none about the delete scheduler's parallelism.

## Evidence
Suite report, service heading `### cloudformation__sns__sqs` (31/41 passed, 10 failed; the other 9 are already filed/owned):

[mismatch] cloudformation__sns__sqs.cfn-independent-branches-provision-concurrently-and-tear-down-in-reverse
Error: File "check_cloudformation__sns__sqs_cfn_independent_branches_provision_concurrently_and_tear_down_in_reverse.py", line 419, in run
  assert overlap_delete >= 0.0, (
AssertionError: QueueA and QueueB delete intervals did not overlap (-0.000s): delstart={'QueueA': 1796596617.579999, 'QueueB': 1796596617.579997} deldone={'QueueA': 1796596617.58, 'QueueB': 1796596617.579998}

Expected (AWS): with overlap_delete = min(deldone[QueueA], deldone[QueueB]) - max(delstart[QueueA], delstart[QueueB]) computed from DescribeStackEvents timestamps, overlap_delete >= 0 — the two independent branches are torn down at the same time once the joining QueuePolicy is gone.

Actual (emulator): overlap_delete = -0.000s. QueueB: DELETE_IN_PROGRESS ...617.579997 -> DELETE_COMPLETE ...617.579998; QueueA: DELETE_IN_PROGRESS ...617.579999 -> DELETE_COMPLETE ...617.580000. Strictly sequential, ~1 microsecond per resource. The earlier assertions of the same check (concurrent CREATE_IN_PROGRESS of the branch heads, JoinPolicy deleted before either branch, SubX deleted before QueueX) all passed, so ordering is right and only concurrency is wrong.

## Steps to Reproduce
1. CreateStack with a diamond template: two AWS::CloudFormation::WaitCondition gates (GateA, GateB, CreationPolicy ResourceSignal Timeout PT10M Count 1), an AWS::SQS::Queue per gate (QueueA DependsOn GateA, QueueB DependsOn GateB), one AWS::SNS::Topic, one AWS::SNS::Subscription per queue (Protocol sqs, Endpoint = Fn::GetAtt Queue.Arn), and one AWS::SQS::QueuePolicy (JoinPolicy) DependsOn [SubA, SubB] listing both queues.
2. Signal both wait conditions and wait for CREATE_COMPLETE.
3. DeleteStack and wait for DELETE_COMPLETE.
4. Page DescribeStackEvents for the stack and extract, per logical id, the earliest DELETE_IN_PROGRESS Timestamp and the latest DELETE_COMPLETE Timestamp.
5. Compute min(deldone[QueueA], deldone[QueueB]) - max(delstart[QueueA], delstart[QueueB]). Expect >= 0 (overlapping windows). Observed: negative — QueueB's delete window closes a microsecond before QueueA's opens, and the same holds for the SubA/SubB and GateA/GateB pairs, showing a one-resource-at-a-time sweep.
