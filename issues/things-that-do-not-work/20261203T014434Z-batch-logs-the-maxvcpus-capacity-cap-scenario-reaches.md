Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__logs.batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it
Issue-Key: batch__logs.batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it|_poll_until#6|Timeout|time.sleep(interval_s)
Issue-Commit: 84b35e0b146a230538596c674475c8766913aadb

# batch__logs: the maxvCpus capacity cap scenario reaches no verdict — the submit → RUNNING → terminal → held-job-placed sequence never completes inside the per-check budget

> _Note: this issue was identified against the code base at commit `84b35e0b146a230538596c674475c8766913aadb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
Cause 1 of 1: a Fargate compute environment capped at computeResources.maxvCpus=1 with two 1-vCPU container jobs never produces an observable capacity-serialisation timeline: the check is cut off with no verdict ("Check timed out after 60.0s") before the first job's RUNNING window, the second job's RUNNABLE hold, the release of the held job and its own awslogs stream can be observed. Failing check: batch__logs.batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it.

AWS: a compute environment's vCPU ceiling serialises placement. Smithy (com.amazonaws.batch): JobStatus = SUBMITTED | PENDING | RUNNABLE | STARTING | RUNNING | SUCCEEDED | FAILED; SubmitJob (POST /v1/submitjob) takes jobQueue, jobDefinition and containerOverrides and answers 200 with jobId/jobArn; ListJobs (POST /v1/listjobs) takes jobQueue + jobStatus and returns jobSummaryList. With maxvCpus=1 and a 1-vCPU job definition, AWS keeps the second submitted job in RUNNABLE — never STARTING/RUNNING, never FAILED — for as long as the first container holds the only vCPU, and ListJobs(jobQueue=<queue>, jobStatus="RUNNABLE") includes that job id. The first job stays RUNNING for as long as its container process runs (here `sh -c 'echo BEGIN=$MARKER; sleep $HOLD; echo DONE=$MARKER'` with HOLD bound per job via containerOverrides.environment) and then reaches SUCCEEDED with container.exitCode 0 and an awslogs stream named from the job definition's awslogs-stream-prefix ("batch/..."). Only then is the held job placed, runs to SUCCEEDED and writes its OWN stream holding exactly BEGIN=SECOND and DONE=SECOND, whose first event timestamp cannot predate the first container's DONE=FIRST. Recorded behavior only for the absolute timings; the requirement is the ordering and the state sequence, not any particular number of seconds.

Emulator: the whole scenario reaches no verdict. The replay reports only `Error: Check timed out after 60.0s` — not a refusal, not a wrong field: the sequence (compute environment VALID, queue VALID, submit, placement, the first container's commanded duration, the terminal transition, the placement of the held job, awslogs delivery of both streams) does not complete inside the per-check budget, so every claim this check makes about the capacity cap is unobservable. An earlier replay of this same check did reach an assertion (the first job left RUNNING after ~20s, i.e. the commanded container duration was ignored, recorded in open issue 20261127T172359Z-batch-logs-a-container-job-s-running-window.md); the emulator has now moved from a wrong timeline to no timeline at all, which is a different failure and a different replay key, so that open issue does not cover this one. Two fixed issues touched this exact scenario — 20261119T120645Z-batch-logs-queued-jobs-are-never-dispatched-a.md and 20261127T155721Z-batch-logs-batch-a-second-job-held-runnable-by-the.md — and their fixes still leave the scenario without a verdict; this is reported as a stall, not as a refusal of any call.

Why: a client that sizes a compute environment by maxvCpus and relies on Batch to queue the overflow gets no observable queueing behavior at all. Nothing can confirm that a job which cannot be placed waits in RUNNABLE instead of failing, that ListJobs(jobStatus=RUNNABLE) reports the backlog a scheduler or dashboard reads, that the held job is eventually placed without being re-submitted, or that two containers were never co-resident (the log-timestamp ordering). Workloads whose correctness depends on capacity-bounded serialisation cannot be developed or tested against the emulator.

Fix: the Batch scheduling/job-execution component behind SubmitJob — the placement loop that debits a compute environment's vCPU budget, holds unplaceable jobs in RUNNABLE, drives a placed attempt's RUNNING→terminal transition from the container actually exiting, and credits the vCPUs back so the held job is placed — must advance the whole sequence promptly enough for the states to be observed, together with the awslogs stream each attempt writes.

Traces: batch__logs.batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it (verdict: mismatch, "Check timed out after 60.0s").

## Evidence
Expected: with computeResources.maxvCpus=1, a queue over it and a 1-vCPU job definition whose command is `sh -c 'echo BEGIN=$MARKER; sleep $HOLD; echo DONE=$MARKER'`: job A (MARKER=FIRST, HOLD long) reaches RUNNING and stays RUNNING for its container's duration; job B (MARKER=SECOND) is observed only in SUBMITTED/PENDING/RUNNABLE while A runs, with B's jobId present in ListJobs(jobQueue=<queue>, jobStatus="RUNNABLE"); A then reaches SUCCEEDED with container.exitCode 0 and a "batch/..." log stream containing DONE=FIRST; B is then placed, reaches SUCCEEDED, and its own distinct stream holds exactly ["BEGIN=SECOND", "DONE=SECOND"] with BEGIN=SECOND timestamped no earlier than A's DONE=FIRST.
Actual: the check produces no verdict at all — the replay reports `Error: Check timed out after 60.0s`, so no status timeline, no RUNNABLE listing and no log stream could be read for either job. (The 60.0s figure is this runner's per-check budget, not a requirement; what is filed is that the scenario never advances to its observable states.)

## Steps to Reproduce
1. CreateComputeEnvironment: MANAGED/FARGATE with computeResources.maxvCpus=1; wait for it to be VALID.
2. CreateJobQueue over that compute environment; wait for VALID. CreateLogGroup for the awslogs destination.
3. RegisterJobDefinition: container command ["sh","-c","echo BEGIN=$MARKER; sleep $HOLD; echo DONE=$MARKER"], vcpu="1", memory="2048", logConfiguration awslogs to that group.
4. SubmitJob #1 with containerOverrides.environment MARKER=FIRST, HOLD=150; poll DescribeJobs until status=RUNNING.
5. SubmitJob #2 with containerOverrides.environment MARKER=SECOND, HOLD=1; poll DescribeJobs on both jobs every 5s and call ListJobs(jobQueue=<queue>, jobStatus="RUNNABLE").
6. Observe: the sequence never reaches the states above inside the per-check budget — the first job's RUNNING window, the second job's RUNNABLE hold and its post-release run are all unobservable.
