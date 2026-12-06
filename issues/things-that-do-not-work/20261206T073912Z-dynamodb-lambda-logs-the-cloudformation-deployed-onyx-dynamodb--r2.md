Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle
Issue-Key: dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle|_reap_log_group#10|Timeout|return
Issue-Commit: 80362eb9e19438fac062aefb677810824d3a08c7

# dynamodb__lambda__logs: the CloudFormation-deployed Onyx DynamoDB-Streams→Lambda lifecycle still reaches no graded verdict — the check is killed at the 60 s cap (1 cause)

> _Note: this issue was identified against the code base at commit `80362eb9e19438fac062aefb677810824d3a08c7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
ONE root cause, grounded in 1 failing check. This replay key has been filed and closed three times (20261106T020636Z-dynamodb-lambda-logs-the-cloudformation-create-of-the.md, 20261117T213136Z-dynamodb-lambda-logs-the-two-stream-onyx-stream.md, 20261127T090406Z-dynamodb-lambda-logs-the-cloudformation-deployed-onyx-dynamodb.md — all status fixed). A resolved issue never covers a failure and the suite marks this check neither OWNED nor ALREADY FILED, so the still-failing key is reported again here. The last resolution measured the assembled estate settling in ~13 s and attributed the residual to per-resource transition windows plus the check's own client cadence, and filed one measured emulator-side contributor separately as the open issue 20261119T000000Z-cloudformation-independent-stack-resources-come-up-one-window-apart.md; that issue carries no replay key for this check, so it does not cover it.

Cause 1 of 1: the six-phase Onyx lifecycle (deploy, setup, pre_invoke, solve, cleanup, destroy) over a CloudFormation stack of two stream-enabled DynamoDB tables, an execution role, a Lambda function and two LATEST DynamoDB-Streams event source mappings still completes no phase inside the per-check budget, so no claim about the estate is graded. Failing check for this cause: dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle.

AWS: the chain real AWS completes end to end is — CloudFormation CreateStack (Smithy: StackName required, TemplateBody @length min 1, Capabilities, Parameters, Tags) followed by DescribeStacks polling until StackStatus reaches the terminal CREATE_COMPLETE with the template's Outputs published (function name, log group, both table names, both stream ARNs); lambda ListEventSourceMappings reporting exactly the two declared mappings, each with StartingPosition=LATEST (EventSourcePosition enum), BatchSize=1 (@range 1..10000) and MaximumRetryAttempts=3 (@range -1..10000); a PutItem on either table delivering a DynamoDB-Streams record to the function, whose stdout lands in /aws/lambda/<function> so FilterLogEvents reads it back (a MODIFY record on a NEW_AND_OLD_IMAGES stream carries OldImage, an INSERT carries none); UpdateEventSourceMapping(Enabled=false) driving both mappings to State="Disabled" (EventSourceMappingConfiguration.State is documented as one of Creating/Enabling/Enabled/Disabling/Disabled/Updating/Deleting); DeleteStack reaching DELETE_COMPLETE; and DescribeStackResources on the deleted stack then being refused with error code ValidationError. The per-phase timings are recorded behavior only: the check budgets 600 s for stack convergence and 420 s for LATEST-mapping arming, i.e. on AWS these stages converge rather than hang.

Emulator: the replay reaches none of those assertions. Verdict [mismatch] with the single detail "Error: Check timed out after 60.0s" — the check is killed inside a poll loop with no phase verdict, so the deploy phase's stack-convergence poll, the arming poll (a fresh key per 20 s round), the two re-probes and the live-log diagnosis are all ungraded. Hypothesis (neither the model nor the recording states it, and the replay output does not narrow it): the block is one of the two long polls the check enters first — DescribeStacks not reaching a terminal CREATE_COMPLETE for this template quickly enough, or the two LATEST DynamoDB-Streams mappings not arming so no stream record reaches the handler's log group — compounded by the per-resource transition windows the last resolution measured on the create and on each dependency level of the teardown. The requirement this cause asserts is that the whole declared estate stand up, deliver and tear down inside a client-sized budget, not merely eventually.

Why: a client deploying this shape gets no usable emulator — a deploy loop polling DescribeStacks for CREATE_COMPLETE, or a stream consumer waiting on its first record, makes no progress inside the time a client allows, and a hang is worse than a wrong answer because there is no error code to branch on.

Fix: the CloudFormation stack-progression state machine for this resource set (AWS::DynamoDB::Table with StreamSpecification, AWS::IAM::Role, AWS::Lambda::Function, AWS::Lambda::EventSourceMapping) — its per-resource transition windows and the instant it publishes Outputs — together with the Lambda DynamoDB-Streams poller that must arm a LATEST mapping and deliver shard records to the function with the handler's output reaching its CloudWatch Logs group. Re-run the check with its per-phase journal and a cap above its own budgets to pin which stage is still the long pole before changing either.

Traces: dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle ([mismatch], "Check timed out after 60.0s"); template deployments/onyx-stream-handler/template.json.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 1206/1450 passed (83.2%), 205 mismatched, 39 errored, bootstrap_signal false. Service heading dynamodb__lambda__logs: 8/9 (89%), 1 failed:

  #### [mismatch] dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle
  Error: Check timed out after 60.0s

Expected (AWS): all six phases complete — the stack reaches CREATE_COMPLETE and publishes its Outputs; ListEventSourceMappings reports the two declared mappings with (StartingPosition, BatchSize, MaximumRetryAttempts) == (LATEST, 1, 3); both LATEST mappings arm so the seeded BAT request is processed and the directly-inserted IN_PROGRESS regression requests are skipped; DescribeTable reports StreamViewType NEW_AND_OLD_IMAGES for both tables; the live-log diagnosis finds every processed record is a MODIFY carrying OldImage; DeleteStack reaches DELETE_COMPLETE and DescribeStackResources on the deleted stack is then refused with error code ValidationError.
Actual (emulator): no phase completes and no assertion is reached; the harness kills the check at its 60 s cap while still inside a poll loop. The check's own budgets are 600 s for stack convergence and 420 s for mapping arming, so it is sitting in one of those polls. Stack names, table names, function names, UUIDs and timestamps are per-run values and are not the requirement; reaching the graded phases inside a client-sized budget is.

Smithy consulted: cloudformation CreateStack/DescribeStacks (StackStatus terminal values), lambda EventSourceMappingConfiguration (StartingPosition enum EventSourcePosition, BatchSize @range 1..10000, MaximumRetryAttempts @range -1..10000, State value set).

## Steps to Reproduce
1. Boot the emulator and replay simparity-behavioral-aws-v1.
2. Run the single check dynamodb__lambda__logs.e2e-diagnose-onyx-lambda-processing-failure-lifecycle (deployments/onyx-stream-handler/template.json) with a cap above the check's own budgets (> ~1100 s) so it can reach a real verdict rather than the harness cap, and keep the phase journal it registers first.
3. Observe the deploy phase: CreateStack with the Onyx template (Capabilities=[CAPABILITY_IAM], Parameters Prefix/MetricNamespace), then poll DescribeStacks for a terminal StackStatus; time how long CREATE_COMPLETE plus the Outputs take.
4. Observe arming: PutItem a fresh arm-NNN key into each table and poll /aws/lambda/<function> with FilterLogEvents until a record from BOTH stream ARNs has reached the handler; time it.
5. Whichever of steps 3 and 4 does not converge within a client-sized budget is the stage to fix; the printed phase journal names it.
6. Re-replay the id in trace_ids to confirm the fix.
