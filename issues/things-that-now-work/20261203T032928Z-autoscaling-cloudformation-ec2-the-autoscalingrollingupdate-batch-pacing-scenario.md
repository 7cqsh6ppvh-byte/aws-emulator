Issue-Severity: MEDIUM
Issue-Commit: fe0e958abf6169cef952e06ab8c081665b4f3d51

# autoscaling__cloudformation__ec2: the AutoScalingRollingUpdate batch-pacing scenario now reaches NO verdict at all — the check is killed at its 60 s replay cap before the create leg ever settles

> _Note: this issue was identified against the code base at commit `fe0e958abf6169cef952e06ab8c081665b4f3d51`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
One net-new root cause, grounded in the one failing autoscaling__cloudformation__ec2 check of this run that the replay report marks neither ALREADY FILED nor OWNED.

Cause 1 of 1: the CloudFormation flow that provisions an AWS::AutoScaling::AutoScalingGroup carrying `UpdatePolicy: AutoScalingRollingUpdate` (DesiredCapacity=3, MaxBatchSize=1, MinInstancesInService=1, MinSuccessfulInstancesPercent=100, WaitOnResourceSignals=true) and then drives two UpdateStack legs over it makes no gradable progress inside a client's budget: the check is cut off by the harness's 60 s ceiling with nothing asserted — not the create leg, not the paced update, not the FAILURE-signal rollback. Failing check id: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal.

AWS: Smithy (services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json) models UpdateStack(StackName required, TemplateBody @length min 1, Parameters, Capabilities) -> {StackId}; DescribeStacks -> Stacks[].StackStatus; and SignalResource(StackName required @pattern ^([a-zA-Z][-a-zA-Z0-9]*)|(arn:...)$, LogicalResourceId required, UniqueId required @length 1..64, Status required enum {SUCCESS, FAILURE}) -> empty body. UpdatePolicy is a template attribute and is not in the model, so for the policy's semantics this is recorded behavior only: with AutoScalingRollingUpdate CloudFormation replaces the group's instances a batch at a time, takes each batch OUT of service before launching its replacements (so the InService count dips to DesiredCapacity - MaxBatchSize and never surges past DesiredCapacity), never drops below MinInstancesInService, and with WaitOnResourceSignals + MinSuccessfulInstancesPercent=100 holds each batch until its replacements SignalResource SUCCESS; a replacement signalling FAILURE cancels the update and drives the stack to UPDATE_ROLLBACK_COMPLETE with the group restored to the prior launch template version. Nothing in this cause is a refusal: there is no diverging HTTP status, error code or error message to quote — the recorded response for every call the check makes is a success, and the divergence is that the flow never reaches any terminal status a reader can grade inside the budget.

Emulator: the replay output for this check is exactly `Error: Check timed out after 60.0s` — the check is killed at the harness ceiling with no assertion reached and no traceback, i.e. the emulator never carried the create-then-two-updates flow to a terminal stack status in that window. This is a REGRESSION IN SYMPTOM, not a repeat of what was filed before: the resolved issue 20261125T013801Z-autoscaling-cloudformation-ec2-an-updatepolicy-autoscalingrollingupdate-is-performed-as-one-atomic.md was grounded in this same check when it got FURTHER — it reached UPDATE_COMPLETE and failed the sampling-adequacy assertion (only 2 samples across a 3-batch update), i.e. the update was an instant atomic swap. That issue is resolved and therefore does not cover this failure, and this is not a refusal of an operation it claimed to fix, so it is filed as a new finding rather than a reopen. Whatever now paces the flow consumes the whole 60 s without producing a terminal status, so the emulator has moved from 'too fast to observe' to 'never gets there'.

Why: a client relying on AWS's behavior uses AutoScalingRollingUpdate because the replacement is paced and bounded — a load balancer keeps serving from the MinInstancesInService instances held back, and a bad revision is caught at the first batch instead of after the whole fleet is gone. Against this emulator such a client gets neither outcome: the stack never settles, so the client cannot tell whether its fleet was replaced, whether the floor held, or whether a FAILURE signal rolled it back. Deployment gates, canaries and waiters that block on DescribeStacks reaching a terminal UPDATE_* status hang, and every behavior that can only be shown by COMPLETING a paced update stays unexercised.

Fix: the UpdatePolicy.AutoScalingRollingUpdate path of the AWS::AutoScaling::AutoScalingGroup resource handler in the CloudFormation provisioner, together with the group-instance replacement pacing it drives in the autoscaling crate's state (the due-instant / materialize-due machinery that already models a reader-visible per-instance replacement span for instance refreshes). The pacing must advance deterministically and bounded: each batch's intermediate state readable while the stack reports UPDATE_IN_PROGRESS, and the whole update reaching a terminal status well inside a client's wait — a paced update must not be purchased by making the flow unterminating. Having made it terminate, the fixer must also confirm the tail this check has never reached: CREATE_COMPLETE with DesiredCapacity signalled instances, an InService floor of exactly DesiredCapacity - MaxBatchSize during each held batch, a ceiling never above DesiredCapacity, every pre-update instance replaced, the group pinned to the new launch template version, every post-update instance 'running' at EC2, and the FAILURE-signal leg ending UPDATE_ROLLBACK_COMPLETE with the restored version's UserData carrying the SUCCESS-signalling marker and a stack event for the group naming the signal.

Traces: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal.

Related but non-covering issues: 20261125T013801Z-autoscaling-cloudformation-ec2-an-updatepolicy-autoscalingrollingupdate-is-performed-as-one-atomic.md (RESOLVED; same check, different symptom — an instantaneous atomic swap rather than a flow that never settles) and the open 20261126T004507Z-autoscaling-cloudformation-ec2-a-rolled-back-autoscalingreplacingupdate-replaces.md (the OTHER policy, AutoScalingReplacingUpdate).

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 1723/2267 passed (76.0%). Service autoscaling__cloudformation__ec2: 5/6 (83%), 1 failed.

Failing check, verbatim from the report:

  #### [mismatch] autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal
  Error: Check timed out after 60.0s

No OWNED-by line and no ALREADY-FILED line accompany this entry, so no filed issue carries its replay key.

There is no traceback and no assertion text: the check was killed before it reached any assertion, so nothing downstream of the deploy was graded. For reference, the check's own internal budgets are far larger than the harness ceiling (create leg 1500 s, each update leg 2400 s, rollback polls 600 s / 900 s), so the 60 s cut means the emulator produced no terminal stack status in the window the replay allows.

What the check does, in order (from the replayed source): (1) DescribeImages for the newest Amazon-owned al2023 x86_64 AMI; (2) CreateStack deployments/asg-rolling-update-signals.yaml with DesiredCapacity=3, MinInstancesInService=1, MaxBatchSize=1, Generation=1, SignalExitCode=0 and poll DescribeStacks for CREATE_COMPLETE; (3) read the group's 3 InService instance ids and its LaunchTemplate version via DescribeAutoScalingGroups; (4) UpdateStack with Generation=2 while sampling DescribeAutoScalingGroups every 10 s until the stack status is terminal; (5) assert the sampled InService floor is exactly DesiredCapacity - MaxBatchSize = 2, never below MinInstancesInService = 1, never above 3, every instance replaced, the group pinned to the new launch template version, every instance 'running' at EC2; (6) UpdateStack with Generation=3 / SignalExitCode=1 and assert UPDATE_ROLLBACK_COMPLETE, the group restored to the prior launch template version whose decoded UserData contains 'signal=0' and not 'signal=1', the group settled back at 3 InService, and a stack event for the AutoScalingGroup whose ResourceStatusReason mentions a signal.

Expected (AWS): every step above completes, with each batch of the update separately observable and separately gated on SignalResource.
Actual (emulator): the run produces no observation at all — `Check timed out after 60.0s`.

Contrast with the resolved issue for the same check (20261125T013801Z): there the stack DID reach UPDATE_COMPLETE and the failure was `AssertionError: only 2 samples were taken across a 3-batch rolling update; at least 9 are needed ...`. The symptom has changed from an unobservably fast update to a flow that never reaches a terminal status, which is why the replay report no longer matches that issue's key.

## Steps to Reproduce
Boot the emulator and point botocore cloudformation / autoscaling / ec2 clients at it.

1. ec2:DescribeImages(Owners=['amazon'], Filters name=al2023-ami-2*-kernel-*-x86_64 / state=available / architecture=x86_64) and take the newest ImageId.
2. cloudformation:CreateStack with a template whose AWS::AutoScaling::AutoScalingGroup has DesiredCapacity=3, a launch template whose UserData calls `aws cloudformation signal-resource --stack-name <stack> --logical-resource-id AutoScalingGroup --unique-id <instance-id> --status SUCCESS`, a CreationPolicy.ResourceSignal requiring 3 signals, and `UpdatePolicy: AutoScalingRollingUpdate: {MaxBatchSize: 1, MinInstancesInService: 1, MinSuccessfulInstancesPercent: 100, WaitOnResourceSignals: true}`.
3. Poll cloudformation:DescribeStacks(StackName=<stack>) for a terminal create status, bounding the wait at a client-realistic ceiling (the replay's is 60 s wall clock for the whole check).
   Observed: the whole flow is cut off at the cap with no terminal status reached and nothing graded.
   Expected: CREATE_COMPLETE, then the two UpdateStack legs below each reaching a terminal status.
4. Record the group's InService instance ids and LaunchTemplate version via autoscaling:DescribeAutoScalingGroups, then cloudformation:UpdateStack with a parameter change that rewrites the launch template UserData (a new launch template version, hence a change to the group's LaunchTemplate property, hence a rolling-update trigger), sampling DescribeAutoScalingGroups every 10 s while the stack reports UPDATE_IN_PROGRESS.
   Expected: three separately-gated batches; the InService count dips to exactly 2 while a batch is held, never below 1, never above 3; the update ends UPDATE_COMPLETE with every pre-update instance replaced and the group pinned to the new version; every post-update instance 'running' in ec2:DescribeInstances.
5. cloudformation:UpdateStack once more with UserData that signals FAILURE.
   Expected: the update is cancelled, the stack ends UPDATE_ROLLBACK_COMPLETE, the group is restored to the prior launch template version whose decoded UserData carries the SUCCESS-signalling marker, the group settles back at 3 InService, and a stack event for the AutoScalingGroup blames a resource signal.
6. Re-replay the check in trace_ids to confirm.
