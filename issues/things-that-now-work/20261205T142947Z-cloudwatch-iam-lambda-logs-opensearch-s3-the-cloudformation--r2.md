Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow
Issue-Key: cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow|_poll_until#30|Timeout|return last
Issue-Commit: 681ce29db2a3737864dcd0b0657f1ce92b629174

# cloudwatch__iam__lambda__logs__opensearch__s3: the CloudFormation search-indexing-pipeline alarm/config workflow still reaches no verdict — the 11-leg deployment-order check is cut off at the 60 s harness cap with no leg graded

> _Note: this issue was identified against the code base at commit `681ce29db2a3737864dcd0b0657f1ce92b629174`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause on the suite's `cloudwatch__iam__lambda__logs__opensearch__s3` group, grounded in the one failing check in that group that the replay report marked neither ALREADY FILED nor OWNED. Prior work on exactly this check: 20261125T035244Z-cloudwatch-iam-lambda-logs-opensearch-s3-the-cloudformation.md was filed and is marked FIXED for this same replay key (`...|_poll_until#30|Timeout|return last`), and the check still reaches no verdict, so the convergence it asked for was not achieved; the closest LIVE open issue on the same mechanism is 20261202T114152Z-opensearch-2-net-new-causes-every-transient-lifecycle.md (opensearch transient lifecycle states released on a wall clock instead of on the caller's next read), which does not carry this check's replay key and therefore does not cover it. This failure is a non-terminating wait, not a refusal, so it is reported as a live divergence rather than as a reopened refusal.

=== Cause 1 of 1: the multi-stack search-indexing-pipeline deployment-order scenario never completes, so none of its 11 legs is graded ===
Failing check: cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow.

AWS:      Smithy (com.amazonaws.cloudformation#CloudFormation): CreateStack is accepted with a StackId and the stack's StackStatus (enum StackStatus: CREATE_IN_PROGRESS | CREATE_COMPLETE | CREATE_FAILED | ROLLBACK_IN_PROGRESS | ROLLBACK_COMPLETE | ROLLBACK_FAILED | ...) is the documented way a client waits: it polls DescribeStacks until the status is terminal, and every poll it issues after a transition is due reports the new status. Pacing beyond that is recorded behavior only: the recording completes this whole scenario — three stacks (search-domain.yaml with an AWS::OpenSearchService::Domain; search-pipeline.yaml with the S3 bucket, indexing Lambda, its role, log group, metric filter and the one-minute CloudWatch alarm; and the deliberately broken search-pipeline-readonly-role.yaml) plus the SigV4-signed domain data-plane calls, a CloudWatch alarm read, a metric-filter datapoint, a stack UPDATE that re-points the index, a drift read, a denial leg and teardown — inside the suite's 60 s per-check budget. Every call on that path answers HTTP 200; no refusal is involved except the ones the scenario exists to grade (the read-only-role variant must be refused or roll back, and a role without es:ESHttpPut must index nothing).

Emulator: the check produces NO verdict and NO leg line at all — the replay reports only `Error: Check timed out after 60.0s`. The check's own budgets are far larger than the cap (the domain stack is given 2400 s, the pipeline stack 900 s, each polled via DescribeStacks every 5 s until a terminal StackStatus), so the harness kills it while it is still waiting on an early hop: nothing in the emulator sleeps, yet the first `hard` leg ("domain") and/or the "deploy" leg never observe a terminal StackStatus inside the cap. Because the timeout carries no stack frame, the exact stalling call is not named by the report; what is observable is that no leg of 11 was recorded, i.e. the sequence makes no gradable progress in 60 s where the recording finishes it.

Why:      a client driving this estate with any deploy tool gets an unbounded wait where AWS settles in seconds: a CreateStack whose DescribeStacks never reaches a terminal status blocks the tool forever, and because the scenario never reaches an assertion, the emulator's behavior for this whole estate is unverified — a stack that silently deployed the read-only-role pipeline as if it were valid, an alarm that reported the wrong configuration, or a metric filter that emitted no datapoint would all be indistinguishable from this result.

Fix:      the CloudFormation stack lifecycle for this estate — CreateStack/DescribeStacks reaching a terminal StackStatus promptly for the AWS::OpenSearchService::Domain, AWS::S3::Bucket, AWS::IAM::Role, AWS::Lambda::Function, AWS::Logs::LogGroup/MetricFilter and AWS::CloudWatch::Alarm resources these three templates declare — together with whichever resource provisioner in that sequence does not return. Where the stall is an opensearch transient state, the owning component is the opensearch state module's transient-window pacing (the same mechanism open issue 20261202T114152Z-opensearch-2-net-new-causes-every-transient-lifecycle.md describes: a due transition must be observation-gated, visible on the caller's NEXT read rather than after an elapsed wall-clock span), because a client polling on a cadence written for a service that takes minutes otherwise pays a whole poll interval per transition and a chained flow never converges. Identify the stalling hop by replaying the listed check and timing each leg: the harness prints one `[leg n/11]` line per graded leg, and the current run prints none.

Traces:   cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow (the only failing check in this group not marked ALREADY FILED or OWNED).

## Evidence
Suite replay against the emulator built from this checkout: 2961/3407 passed (86.9%), 367 mismatched, 79 errored, 0 skipped. Group `cloudwatch__iam__lambda__logs__opensearch__s3`: 1/2 (50%), 1 failed.

#### [mismatch] cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow
  Error: Check timed out after 60.0s

No `[leg n/11]` line was emitted, so not one of the check's eleven legs (domain, deploy, wiring, search, logs, metrics, alarm, update, drift, denial, teardown) reached a verdict.

The check (CHECK=cfn-search-indexing-pipeline-alarm-config-workflow, GROUP=deployment-order, SERVICES=[cloudwatch, iam, lambda, logs, opensearch, s3]) does, in order:
  1. `legs.hard("domain")` -> `_deploy_cfn(search-domain.yaml, parameters={DomainName: <=28 chars, EngineVersion: OpenSearch_2.11}, timeout_s=2400.0)`, which calls CreateStack then polls `describe_stacks(StackName=...)["Stacks"][0]["StackStatus"]` every 5 s until it is one of CREATE_COMPLETE / CREATE_FAILED / ROLLBACK_COMPLETE / ROLLBACK_FAILED, and reads Outputs DomainEndpoint and DomainArn.
  2. `legs.hard("deploy")` -> `_deploy_cfn(search-pipeline.yaml, timeout_s=900.0)` with BucketName / FunctionName / DomainEndpoint / DomainArn / IndexName / MetricNamespace / MetricName, then nine graded legs over the deployed estate and an in-band teardown.

Expected (AWS, per the recording): every CreateStack settles to a terminal StackStatus in dependency order well inside the 60 s budget, the alarm reports its deployed configuration, the metric filter yields a datapoint, the stack UPDATE re-points the index in place, the es:ESHttpPut-less role indexes nothing, and teardown stops delivery — all eleven legs gradable.
Actual (emulator): no leg, no assertion and no response-level divergence are produced; the check is killed by the 60 s cap while still polling. Stack names, domain names, bucket/function names, index names and the metric name are per-run values generated by `ctx.unique_name` and are not part of the requirement; the requirement is that each poll after a due transition reports the new StackStatus and that the sequence terminates.

Prior filing for the same replay key: 20261125T035244Z-cloudwatch-iam-lambda-logs-opensearch-s3-the-cloudformation.md (marked fixed) — the workflow still reaches no verdict.

## Steps to Reproduce
1. git clone the repo and let the behavioral suite build and boot the emulator from it.
2. cloudformation.CreateStack from the check's `deployments/search-domain.yaml` (an AWS::OpenSearchService::Domain, EngineVersion OpenSearch_2.11, DomainName <= 28 chars) with Capabilities [CAPABILITY_IAM, CAPABILITY_NAMED_IAM].
3. Poll cloudformation.DescribeStacks(StackName=...) every 5 s and time how long StackStatus takes to leave CREATE_IN_PROGRESS for a terminal value, and read Outputs DomainEndpoint / DomainArn. Observe that this does not settle inside the suite's 60 s per-check budget.
4. If step 3 does settle, continue with CreateStack from `deployments/search-pipeline.yaml` (S3 bucket, indexing Lambda + role, log group, metric filter, one-minute CloudWatch alarm) parameterised with that endpoint/ARN and poll it the same way; the stall is whichever of these hops does not reach a terminal StackStatus promptly.
5. Expected: every stack reaches a terminal StackStatus in seconds, so the eleven legs (domain, deploy, wiring, search, logs, metrics, alarm, update, drift, denial, teardown) all report a verdict. Observed: `Check timed out after 60.0s` with no leg line at all.
6. Re-replay cloudwatch__iam__lambda__logs__opensearch__s3.cfn-search-indexing-pipeline-alarm-config-workflow to confirm the fix; the run must print 11 `[leg n/11]` lines.
