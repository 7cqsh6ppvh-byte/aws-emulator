Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch.compute-environment-disabled-withholds-placement-until-reenabled
Issue-Shape-Id: com.amazonaws.batch#AWSBatchV20160810
Issue-Key: batch.compute-environment-disabled-withholds-placement-until-reenabled|run#17|Timeout|_assert_withheld(
Issue-Commit: 81d0d972f3e03415448dae6838d43f0ebc1da2b0

# batch: the DISABLED-compute-environment withholding scenario reaches no verdict — the submit → control-placement → re-enable → release sequence never completes inside the check budget (1 cause)

> _Note: this issue was identified against the code base at commit `81d0d972f3e03415448dae6838d43f0ebc1da2b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
One net-new root cause in the batch emulator, found by replaying the behavioral suite (simparity-behavioral-aws-v1). The failing check never reaches any assertion: it is killed by the per-check budget after 60.0s, so the whole DISABLED/ENABLED placement differential it exists to grade is unexercised against the emulator.

Cause 1 of 1: a Batch job's placement lifecycle never advances to an observable state, so the DISABLED-withholds / re-ENABLED-releases scenario reaches no verdict.

AWS: Batch's job plane advances a submitted job through the modeled status ladder (Smithy: JobStatus = SUBMITTED, PENDING, RUNNABLE, STARTING, RUNNING, SUCCEEDED, FAILED; SubmitJob POST /v1/submitjob -> {jobArn, jobName, jobId}; DescribeJobs POST /v1/describejobs -> DescribeJobsResponse.jobs: JobDetailList). Concretely, for the behavior under test:
  - a job on an ENABLED queue whose compute environment is ENABLED and VALID is PLACED: DescribeJobs reports status STARTING/RUNNING/SUCCEEDED and, from STARTING onward, JobDetail.container.taskArn naming the backing ECS task (at STARTING, JobDetail.attempts is still [] and startedAt is absent);
  - a job whose only compute environment is in state DISABLED is WITHHELD: it stays in RUNNABLE indefinitely, with no attempts and no startedAt, while DescribeComputeEnvironments still reports state DISABLED and status VALID (state and status are independent fields);
  - UpdateComputeEnvironment (POST /v1/updatecomputeenvironment, input {computeEnvironment, state: CEState}) moving that environment to ENABLED releases the ALREADY-SUBMITTED job with no resubmission: it reaches SUCCEEDED with exactly one attempts[] entry whose container names a taskArn, with startedAt set, and startedAt no earlier than the control job's stoppedAt.
  - the supporting control plane settles on bounded timescales: CreateComputeEnvironment reaches status VALID, CreateJobQueue reaches status VALID, and a just-created IAM role is readable by GetRole.
All of the above is modeled/documented behavior; the concrete ARNs, task ids and epoch timestamps a run produces are per-run values and are not part of the requirement.

Emulator: nothing of the sequence is gradeable. The check is terminated with 'Check timed out after 60.0s' before it reaches its first assertion on the withheld job, so the emulator never produced, inside that budget, the chain of observables the scenario needs: a compute environment/job queue that settles VALID, a control job that reports a container.taskArn once placed, a withheld job held in RUNNABLE, and a released job reaching SUCCEEDED with exactly one attempt. The suite reports no error from any individual API call — the sequence simply never converges.
Hypothesis (not stated by the model or by the recording): the stall is in the Fargate job/compute-environment lifecycle rather than in a single refusal. The same emulator is already known to leave a placed Fargate job without taskArn/attempts and to settle it FAILED with an emulator-authored reason (open issue 20261109T161717Z-batch-3-net-new-causes-tag-untag-204.md, cause 3; also 20261106T090000Z-batch-s3-a-placed-job-s-container-is-never-run.md and 20261107T153156Z-batch-logs-a-placed-batch-job-ends-failed.md). Those issues carry OTHER fixtures/checks as their replay keys and none of them owns this check, so this scenario — the DISABLED/ENABLED placement gate and the release on UpdateComputeEnvironment, which none of them exercises — stays unverified even after they are closed; it must be closed against THIS check.

Why: a client relying on AWS's behavior uses the compute environment state as the placement switch — drain a fleet by setting state DISABLED, confirm queued work piles up in RUNNABLE untouched, then set it back to ENABLED and expect the already-queued jobs to run without resubmission. Against this emulator that control loop has no observable effect it can wait on: a poller waiting for RUNNABLE-with-no-attempt, for container.taskArn after placement, or for SUCCEEDED after re-enabling, hangs until its own timeout. Worse, because the differential never materializes, a user cannot distinguish 'withheld because DISABLED' from 'never placed at all', which is precisely the safety property the DISABLED state is used for.

Fix: the Batch job-lifecycle state machine and its placement scheduler (the SubmitJob/DescribeJobs job-state advance for platformCapabilities FARGATE, including the compute-environment-state gate that must hold a job in RUNNABLE while its environment is DISABLED and release it on UpdateComputeEnvironment -> ENABLED), together with the compute-environment and job-queue status transitions that must settle VALID promptly, and the DescribeJobs serializer that must then report attempts[0].container.taskArn and startedAt. The sequence must converge on a timescale a client can wait on, not only eventually.

Traces: behavioral check batch.compute-environment-disabled-withholds-placement-until-reenabled.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, 284/299 passed; emulator up and serving (all other batch checks reached verdicts).

Failing check (service heading '### batch'):
  [mismatch] batch.compute-environment-disabled-withholds-placement-until-reenabled
  Error: Check timed out after 60.0s

The check never reached an assertion, so there is no per-field expected/actual pair; the divergence is that the emulator does not produce the scenario's observables at all. What the check would have graded, had the sequence converged (from its own body):
  - control job on the ENABLED compute environment: DescribeJobs status in {STARTING, RUNNING, SUCCEEDED} AND container.taskArn present ('reported <status> but named no ECS task, so it was not really placed');
  - withheld job on the DISABLED compute environment, sampled at least 3 times over a window of 3x the control's measured placement latency: status == 'RUNNABLE', attempts falsy, 'startedAt' absent;
  - DescribeComputeEnvironments for the withholding environment: state == 'DISABLED' at the end of that window, status == 'VALID';
  - control job terminal status == 'SUCCEEDED';
  - after UpdateComputeEnvironment(computeEnvironment=<ce>, state='ENABLED'): the environment settles state ENABLED / status VALID, and the previously withheld job — never resubmitted — reaches SUCCEEDED with len(attempts) == 1, attempts[0].container.taskArn present, startedAt an int, and startedAt >= control.stoppedAt.

Model citations (Smithy, com.amazonaws.batch#AWSBatchV20160810): SubmitJob -> http POST /v1/submitjob, output {jobArn, jobName, jobId}; DescribeJobs -> http POST /v1/describejobs, output jobs: JobDetailList; UpdateComputeEnvironment -> http POST /v1/updatecomputeenvironment, input {computeEnvironment (required), state: CEState}, output {computeEnvironmentName, computeEnvironmentArn}, errors ClientException 400 / ServerException 500; JobStatus = [SUBMITTED, PENDING, RUNNABLE, STARTING, RUNNING, SUCCEEDED, FAILED]; JobDetail.{status, statusReason, attempts: AttemptDetails, startedAt, stoppedAt, container}; AttemptContainerDetail.taskArn.

No per-run value (ARN, task id, ip, epoch timestamp, request id) is part of the requirement — only the statuses, the presence of container.taskArn/attempts/startedAt, and the ordering startedAt >= control.stoppedAt.

## Steps to Reproduce
Replay behavioral check batch.compute-environment-disabled-withholds-placement-until-reenabled, or reproduce by hand against the emulator:
1. Create an ECS task execution role (IAM CreateRole + AttachRolePolicy with AmazonECSTaskExecutionRolePolicy) and a VPC with one public subnet and its default security group.
2. CreateComputeEnvironment twice (type MANAGED, FARGATE compute resources on that subnet/security group, service-linked role): one with state ENABLED, one with state DISABLED. Poll DescribeComputeEnvironments until each reports status VALID; assert the DISABLED one reports state DISABLED with status VALID.
3. CreateJobQueue twice (state ENABLED, priority 10), each ordering one of the two compute environments; poll DescribeJobQueues until each reports status VALID.
4. RegisterJobDefinition: type container, platformCapabilities [FARGATE], image public.ecr.aws/docker/library/busybox:1.36, command ['/bin/sh','-c','exit 0'], the execution role, resourceRequirements VCPU 0.25 / MEMORY 512, assignPublicIp ENABLED.
5. SubmitJob to the queue backed by the DISABLED compute environment (the withheld job), then SubmitJob the same definition to the queue backed by the ENABLED one (the control).
6. Poll DescribeJobs on the control until status is STARTING/RUNNING/SUCCEEDED and assert container.taskArn is present — AWS places it; the emulator never reports a placed job here, and the poll does not converge.
7. While the control runs, poll DescribeJobs on the withheld job: AWS keeps it status RUNNABLE with no attempts and no startedAt.
8. Wait for the control to reach SUCCEEDED, then call UpdateComputeEnvironment(computeEnvironment=<withheld CE>, state='ENABLED') and poll until it reports state ENABLED / status VALID.
9. Poll DescribeJobs on the withheld job: AWS releases it, with no resubmission, to SUCCEEDED with exactly one attempts[] entry carrying container.taskArn, with startedAt set and startedAt >= the control's stoppedAt.
Against the emulator the run is killed by the 60s check budget before step 7 can be graded.
