Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch.concurrent-consumable-resource-allocation-enforces-capacity
Issue-Shape-Id: com.amazonaws.batch#AWSBatchV20160810
Issue-Key: batch.concurrent-consumable-resource-allocation-enforces-capacity|run#24|AssertionError|assert (status_a in running_statuses) != (status_b in running_statuses), (
Issue-Commit: 8093f674b9f6600952eeed7e6ae9d5873f2c3bee

# batch: a consumable resource's totalQuantity does not gate job placement — two jobs each claiming the single available unit both run concurrently

> _Note: this issue was identified against the code base at commit `8093f674b9f6600952eeed7e6ae9d5873f2c3bee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
Cause 1 of 1: Batch's consumable-resource scheduler gate is not implemented, so a job whose required quantity exceeds the resource's currently available quantity is placed anyway instead of being held in RUNNABLE.

AWS: a consumable resource created with CreateConsumableResource (resourceType REPLENISHABLE, totalQuantity N) is a capacity pool; a job definition / SubmitJob carries consumableResourceProperties.consumableResourceList[].quantity (Smithy: ConsumableResourceRequirement.quantity — "The quantity of the consumable resource that is needed"), and DescribeConsumableResource reports totalQuantity / inUseQuantity ("The amount of the consumable resource that is currently in use") / availableQuantity. AWS admits a job out of RUNNABLE only when the resource has at least the requested quantity available; the remaining contenders stay in a pending status (SUBMITTED/PENDING/RUNNABLE) until a REPLENISHABLE unit is released by a finishing job (Smithy: CreateConsumableResourceRequest.resourceType — REPLENISHABLE "Indicates whether the resource is available to be re-used after a job completes"). With totalQuantity=1 and two jobs each requiring quantity=1, exactly one of the two may ever be past RUNNABLE at a time, and the loser's startedAt must be at or after the winner's stoppedAt. Neither the model nor the recording defines an error for this — it is a scheduling/admission rule, not a refusal, so no error code or status is at issue; the requirement is observable only in the two jobs' DescribeJobs statuses and timestamps and in DescribeConsumableResource's quantities.

Emulator: both contenders are admitted. The replayed check submitted two jobs concurrently against a REPLENISHABLE resource with totalQuantity=1, each job requiring quantity=1, on a compute environment with deliberately generous vCPU capacity (maxVcpus=4) so that the only binding constraint is the consumable resource. After waiting for one job to be observed STARTING/RUNNING, DescribeJobs reported a=SUCCEEDED and b=STARTING — i.e. BOTH jobs had progressed past RUNNABLE, and neither was still in a pending status. The check fails at `assert (status_a in running_statuses) != (status_b in running_statuses)` with `AssertionError: exactly one job should have progressed past RUNNABLE, got a=SUCCEEDED b=STARTING`. Hypothesis: the placement path never consults the consumable-resource pool at all; DescribeConsumableResource's inUseQuantity stayed within totalQuantity during the sampling window (the preceding inUseQuantity<=1 / availableQuantity==totalQuantity-inUseQuantity assertions passed), which is consistent with admission simply not charging or checking the pool rather than with a race in the accounting.

Why: a client that models a scarce external resource (a licence seat, a connection slot, a quota of an on-prem device) as a Batch consumable resource relies on Batch serialising jobs against it. Against the emulator every contender runs at once, so a workflow that is correct on AWS over-subscribes the resource under the emulator, and any test asserting the mutual exclusion — or asserting that the second job's startedAt follows the first job's stoppedAt — passes on AWS and fails here. The error is silent: no refusal, no event, just too many jobs running.

Fix: the job-placement/admission path of the Batch service (the scheduler step that moves a job from RUNNABLE to STARTING) must evaluate the job's consumableResourceProperties.consumableResourceList against each named resource's availableQuantity, hold the job in RUNNABLE when any required quantity is unavailable, charge inUseQuantity on admission, and credit it back on terminal state for REPLENISHABLE resources (NON_REPLENISHABLE never returns the units). The consumable-resource state owning totalQuantity/inUseQuantity/availableQuantity must be the single place the gate reads and updates, so DescribeConsumableResource and the placement decision cannot disagree.

This is distinct from the already-open batch scheduling issues: 20261130T122116Z-batch-2-net-new-causes-a-job-s.md (attemptDurationSeconds firing before the attempt runs / CE DISABLED withholding placement) and 20261203T014434Z-batch-logs-the-maxvcpus-capacity-cap-scenario-reaches.md (the vCPU capacity cap) — neither covers the consumable-resource pool as a placement constraint.

Traces: batch.concurrent-consumable-resource-allocation-enforces-capacity.

## Evidence
Check: batch.concurrent-consumable-resource-allocation-enforces-capacity

Setup (from the replayed check): MANAGED/FARGATE compute environment with maxVcpus=4; one job queue; CreateConsumableResource(resourceType="REPLENISHABLE", totalQuantity=1); a job definition whose consumableResourceProperties.consumableResourceList is [{consumableResource: <cr-arn>, quantity: 1}] running `sleep 40`; two jobs submitted concurrently.

Expected (AWS): exactly one of the two jobs is past RUNNABLE at any instant — one in {STARTING, RUNNING, SUCCEEDED} and the other in {SUBMITTED, PENDING, RUNNABLE}; DescribeConsumableResource reports inUseQuantity == 1 while held, availableQuantity == totalQuantity - inUseQuantity == 0; both jobs eventually SUCCEEDED, final inUseQuantity == 0, and the loser's startedAt >= the winner's stoppedAt.

Actual (emulator): both jobs were admitted. DescribeJobs reported job_a status SUCCEEDED and job_b status STARTING simultaneously — no contender ever held in a pending status.

  File "check_batch_concurrent_consumable_resource_allocation_enforces_capacity.py", line 108, in run
    assert (status_a in running_statuses) != (status_b in running_statuses), (
  AssertionError: exactly one job should have progressed past RUNNABLE, got a=SUCCEEDED b=STARTING

No error code, HTTP status or message is involved: every call returned 200. The divergence is the admission decision and the resulting job statuses. (SUCCEEDED/STARTING are the status values recorded in this run; the requirement is the mutual exclusion between the running set and the pending set, not these particular labels.)

## Steps to Reproduce
1. CreateConsumableResource(consumableResourceName=<name>, resourceType="REPLENISHABLE", totalQuantity=1).
2. Create a MANAGED FARGATE compute environment with maxVcpus=4 (so vCPU is not the binding constraint) and a job queue bound to it.
3. RegisterJobDefinition with consumableResourceProperties={"consumableResourceList": [{"consumableResource": <cr-arn>, "quantity": 1}]} and a container command that runs for ~40 s.
4. SubmitJob twice against that queue/definition, concurrently.
5. Poll DescribeJobs until either job reports STARTING or RUNNING, then read both jobs' status.
   Expected: one job in {STARTING, RUNNING, SUCCEEDED} and the other in {SUBMITTED, PENDING, RUNNABLE}.
   Observed: both past RUNNABLE (a=SUCCEEDED, b=STARTING).
6. Also poll DescribeConsumableResource(consumableResource=<cr-arn>) during the contention window: inUseQuantity must be 1 and availableQuantity 0 while a unit is held, and inUseQuantity must return to 0 once both jobs are terminal.
7. After both jobs reach SUCCEEDED, compare DescribeJobs timestamps: the second job's startedAt must be >= the first job's stoppedAt.
