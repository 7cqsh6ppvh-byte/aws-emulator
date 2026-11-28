Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__ecr__lambda__logs.refarch-batch-fargate-compute-environment-omits-vcpu-floors
Issue-Key: batch__ecr__lambda__logs.refarch-batch-fargate-compute-environment-omits-vcpu-floors|run#16|KeyError|assert est['jq']['serviceEnvironmentOrder'] == [], (
Issue-Commit: 467168a1850c2885e3b3cbab2ac12803ce20e349

# batch DescribeJobQueues omits serviceEnvironmentOrder, so a queue created without service environments has no such key at all

> _Note: this issue was identified against the code base at commit `467168a1850c2885e3b3cbab2ac12803ce20e349`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeJobQueues

## Description
One net-new root cause.

Cause 1 of 1: DescribeJobQueues (and the JobQueueDetail it serializes) leaves `serviceEnvironmentOrder` out of the response entirely for a job queue that was created with no service environments, instead of reporting it as a present, empty list.

AWS: Smithy: `com.amazonaws.batch#JobQueueDetail$serviceEnvironmentOrder` targets `ServiceEnvironmentOrders` (a list of `ServiceEnvironmentOrder{order, serviceEnvironment}`) and is documented as "The order of the service environment associated with the job queue". The member is not `@required`, so the model alone does not force it onto the wire; recorded behavior only for the emptiness rule: the recording shows real Batch answering DescribeJobQueues for a queue created by CreateJobQueue with only `computeEnvironmentOrder` (no `serviceEnvironmentOrder`) with the key PRESENT and set to the empty list `[]`, exactly as it does for the sibling list members `computeResources.instanceTypes` and `computeResources.ec2Configuration` on a Fargate compute environment. The call succeeds (HTTP 200); there is no error code involved — the divergence is purely in the serialized body.

Emulator: the key is absent from every `jobQueues[*]` entry. The replay reads `jobQueues[0]['serviceEnvironmentOrder']` and raises `KeyError: 'serviceEnvironmentOrder'`. Every other member the same check reads back on the same response (jobQueueType `ECS_FARGATE`, `computeEnvironmentOrder` as a one-entry list at order 1, `priority`) is correct, so this is a single missing member, not a broken response.

Why: a client that walks DescribeJobQueues output and reads `serviceEnvironmentOrder` — to decide whether a queue is attached to a service environment, or to render the queue's full configuration — crashes with a key/attribute error against the emulator while the same code works against AWS. An omitted list is not equivalent to an empty list for consumers: absent means "unknown/not reported", empty means "attached to none", and only the latter is what Batch reports.

Fix: the DescribeJobQueues handler/serializer for this service — `services/service-com-amazonaws-batch-awsbatchv20160810/src/ops/describe_job_queues.rs` — together with whatever initializes the stored job-queue record in `CreateJobQueue`, so that a queue holding no service-environment order serializes the member as an empty list rather than skipping it. No other member of the response needs to change.

Traces: batch__ecr__lambda__logs.refarch-batch-fargate-compute-environment-omits-vcpu-floors.

## Evidence
Check: batch__ecr__lambda__logs.refarch-batch-fargate-compute-environment-omits-vcpu-floors (verdict: error).

Sequence: CreateComputeEnvironment(type=MANAGED, state=ENABLED, computeResources={type=FARGATE, maxvCpus=4, subnets, securityGroupIds}) -> polled to status VALID; CreateJobQueue(priority=1, state=ENABLED, computeEnvironmentOrder=[{order:1, computeEnvironment:<ce arn>}]) -> polled to status VALID; DescribeJobQueues(jobQueues=[<jq arn>]).

Expected (AWS): the single jobQueues entry carries serviceEnvironmentOrder == [] (present, empty) alongside jobQueueType == 'ECS_FARGATE', computeEnvironmentOrder == [{'order': 1, 'computeEnvironment': <ce arn>}] and priority == 1.

Actual (emulator): the jobQueues entry has no serviceEnvironmentOrder key; the assertion `est['jq']['serviceEnvironmentOrder'] == []` raises:
  KeyError: 'serviceEnvironmentOrder'
(raised at check line 62, i.e. the `assert est['jq']['serviceEnvironmentOrder'] == []` step, after the jobQueueType, computeEnvironmentOrder and priority assertions on the same response had all passed).

Model citation: Smithy JobQueueDetail$serviceEnvironmentOrder -> ServiceEnvironmentOrders (list of ServiceEnvironmentOrder{order:Integer required, serviceEnvironment:String required}); not @required, so emptiness is recorded behavior rather than a model constraint.

## Steps to Reproduce
1. Create a VPC subnet set and security group (any), then call batch CreateComputeEnvironment with computeEnvironmentName=<name>, type='MANAGED', state='ENABLED', computeResources={'type':'FARGATE','maxvCpus':4,'subnets':[...],'securityGroupIds':[...]}; wait until DescribeComputeEnvironments reports status VALID.
2. Call batch CreateJobQueue with jobQueueName=<name>, priority=1, state='ENABLED', computeEnvironmentOrder=[{'order':1,'computeEnvironment':<compute environment arn>}] and NO serviceEnvironmentOrder; wait until DescribeJobQueues reports status VALID.
3. Call batch DescribeJobQueues(jobQueues=[<job queue arn>]) and inspect jobQueues[0].
4. Observe that the response has no 'serviceEnvironmentOrder' key. AWS returns 'serviceEnvironmentOrder': [].
5. Replay check batch__ecr__lambda__logs.refarch-batch-fargate-compute-environment-omits-vcpu-floors to confirm the fix.
