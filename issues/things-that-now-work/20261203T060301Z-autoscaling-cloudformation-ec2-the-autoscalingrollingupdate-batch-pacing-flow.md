Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal
Issue-Key: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal|_update_and_sample#17|Timeout|time.sleep(interval_s)
Issue-Commit: de695604456ea39f6c25ba2d99943fb92a84ad7b

# autoscaling__cloudformation__ec2: the AutoScalingRollingUpdate batch-pacing flow still reaches no verdict — the create-then-two-updates run never settles inside the replay cap

> _Note: this issue was identified against the code base at commit `de695604456ea39f6c25ba2d99943fb92a84ad7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
One net-new root cause, grounded in the single failing autoscaling__cloudformation__ec2 check of this run that the replay report marks neither ALREADY FILED nor OWNED (no open issue carries this check's replay key, so the report does not attribute it; the open 20261203T032928Z-autoscaling-cloudformation-ec2-the-autoscalingrollingupdate-batch-pacing-scenario.md describes the same symptom but is not bound to this key and therefore does not cover it — this filing re-grounds that cause rather than adding a second one, and the two should be closed together).

Cause 1 of 1: a CloudFormation flow over an AWS::AutoScaling::AutoScalingGroup carrying UpdatePolicy AutoScalingRollingUpdate (DesiredCapacity=3, MaxBatchSize=1, MinInstancesInService=1, MinSuccessfulInstancesPercent=100, WaitOnResourceSignals=true) plus a CreationPolicy ResourceSignal makes no gradable progress: nothing in the create leg or either update leg reaches a terminal stack status inside a client's wait, so not one of the policy's properties is observable.

AWS: Smithy (services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json) models CreateStack/UpdateStack(StackName required, TemplateBody, Parameters, Capabilities) -> {StackId}, DescribeStacks -> Stacks[].StackStatus, and SignalResource(StackName, LogicalResourceId, UniqueId, Status enum {SUCCESS, FAILURE}) -> empty body. UpdatePolicy and CreationPolicy are template attributes and are not in any model, so their semantics are recorded behavior only: with a CreationPolicy ResourceSignal the stack stays CREATE_IN_PROGRESS until the required number of instances signal SUCCESS and then reaches CREATE_COMPLETE; with AutoScalingRollingUpdate the group is replaced one batch at a time, each batch taken OUT of service before its replacement launches (so the InService count dips to DesiredCapacity - MaxBatchSize = 2 and never surges above DesiredCapacity = 3), never below MinInstancesInService = 1, each batch held until its replacement signals SUCCESS, and the update ends UPDATE_COMPLETE with the group pinned to the new launch template version; a replacement signalling FAILURE cancels the update, the stack ends UPDATE_ROLLBACK_COMPLETE with the prior launch template version restored and a stack event for the group blaming the signal. No call in this flow is a refusal: every recorded response is a success, so there is no diverging HTTP status, error code or error message to quote — the divergence is that no terminal status is ever produced.

Emulator: the replay output for this check is exactly `Error: Check timed out after 60.0s` — the check is killed at the harness ceiling with no assertion reached and no traceback. The emulator's own budgets are not the limit: the check's internal deadlines are 1500 s for the create leg and 2400 s per update leg, i.e. far larger than the 60 s the replay allows, so the cut means the flow had not settled at all.

Why: a client uses AutoScalingRollingUpdate precisely because the replacement is paced and bounded — a load balancer keeps serving from the instances held back, and a bad revision is caught at the first batch. Against this emulator the client gets neither: DescribeStacks never reaches a terminal UPDATE_*/CREATE_* status, so every waiter, deployment gate and canary that blocks on it hangs, and the client cannot tell whether its fleet was replaced, whether the in-service floor held, or whether a FAILURE signal rolled it back.

Fix: the CreationPolicy ResourceSignal and UpdatePolicy.AutoScalingRollingUpdate paths of the AWS::AutoScaling::AutoScalingGroup resource handler in the CloudFormation provisioner, together with the group-instance replacement pacing they drive in the autoscaling crate's state. The pacing must advance deterministically and terminate well inside a client's wait, with each batch's intermediate state readable while the stack reports UPDATE_IN_PROGRESS — a paced update must not be bought by making the flow unterminating.

Traces: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 1728/2267 passed (76.2%). Service autoscaling__cloudformation__ec2: 5/6 (83%), 1 failed.

Failing check, verbatim from the report:

  #### [mismatch] autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal
  Error: Check timed out after 60.0s

No OWNED-by line and no ALREADY-FILED line accompany this entry, so no filed issue carries its replay key.

There is no traceback and no assertion text: the check was killed before reaching any assertion, so nothing was graded. The check's own internal budgets are much larger than the harness ceiling (create leg 1500 s, each update leg 2400 s), so the 60 s cut means no terminal stack status was produced in the window the replay allows.

What the check does, in order (from the replayed source): (1) ec2:DescribeImages for the newest Amazon-owned AL2023 x86_64 AMI; (2) cloudformation:CreateStack of deployments/asg-rolling-update-signals.yaml with DesiredCapacity=3, MinInstancesInService=1, MaxBatchSize=1, Generation=1, SignalExitCode=0, polling DescribeStacks for CREATE_COMPLETE; (3) autoscaling:DescribeAutoScalingGroups to read the 3 InService instance ids and the group's LaunchTemplate version; (4) cloudformation:UpdateStack with Generation=2 while sampling DescribeAutoScalingGroups every 10 s until the stack status is terminal; (5) assert UPDATE_COMPLETE, at least 9 samples taken, sampled InService floor exactly 2 (= DesiredCapacity - MaxBatchSize), never below 1, never above 3, every pre-update instance replaced, the group pinned to the new launch template version and every post-update instance 'running' at ec2:DescribeInstances; (6) cloudformation:UpdateStack with Generation=3 / SignalExitCode=1 and assert UPDATE_ROLLBACK_COMPLETE with the prior version restored.

Expected (AWS): every step above completes, each batch separately observable and separately gated on SignalResource.
Actual (emulator): no observation at all — `Check timed out after 60.0s`.

## Steps to Reproduce
Boot the emulator and point botocore cloudformation / autoscaling / ec2 clients at it.

1. ec2:DescribeImages(Owners=['amazon'], Filters name=al2023-ami-2*-kernel-*-x86_64 / state=available / architecture=x86_64); take the newest ImageId.
2. cloudformation:CreateStack with a template whose AWS::AutoScaling::AutoScalingGroup has DesiredCapacity=3, a launch template whose UserData calls `aws cloudformation signal-resource --stack-name <stack> --logical-resource-id AutoScalingGroup --unique-id <instance-id> --status SUCCESS`, a CreationPolicy.ResourceSignal requiring 3 signals, and UpdatePolicy: AutoScalingRollingUpdate: {MaxBatchSize: 1, MinInstancesInService: 1, MinSuccessfulInstancesPercent: 100, WaitOnResourceSignals: true}.
3. Poll cloudformation:DescribeStacks(StackName=<stack>) for a terminal create status, bounding the wait at a client-realistic ceiling (the replay's whole-check ceiling is 60 s wall clock).
   Observed: the flow is cut off at the cap with no terminal status reached and nothing graded.
   Expected: CREATE_COMPLETE with 3 signalled InService instances.
4. Record the InService instance ids and LaunchTemplate version via autoscaling:DescribeAutoScalingGroups, then cloudformation:UpdateStack with a parameter change that rewrites the launch template UserData (a new launch template version, hence a change to the group's LaunchTemplate property, hence a rolling-update trigger), sampling DescribeAutoScalingGroups every 10 s while the stack reports UPDATE_IN_PROGRESS.
   Expected: three separately-gated batches; the InService count dips to exactly 2 while a batch is held, never below 1, never above 3; UPDATE_COMPLETE with every pre-update instance replaced and the group pinned to the new version; every post-update instance 'running' in ec2:DescribeInstances.
5. cloudformation:UpdateStack once more with UserData that signals FAILURE.
   Expected: the update is cancelled, the stack ends UPDATE_ROLLBACK_COMPLETE, the group is restored to the prior launch template version, it settles back at 3 InService, and a stack event for the AutoScalingGroup blames a resource signal.
6. Re-replay autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal to confirm.

## Resolution

The cause as filed — "nothing in the create leg or either update leg reaches a terminal stack
status inside a client's wait, so not one of the policy's properties is observable" — does not
hold any more, and the check it was grounded in cannot reach a verdict against any target
however faithful, because one of its own windows is longer than the replay's per-check ceiling.

Driven by hand over one emulator in the recorded check's own shape, every leg of the flow is
served and settles inside the wait a client gives a deploy:

* `CreateStack` of a group carrying `CreationPolicy.ResourceSignal` stays `CREATE_IN_PROGRESS`
  until the group's own instances signal and then reaches `CREATE_COMPLETE` with the declared
  capacity in service;
* `UpdateStack` whose revision rewrites the instances' boot configuration is carried out as the
  batched replacement `UpdatePolicy.AutoScalingRollingUpdate` asks for: while the stack reports
  `UPDATE_IN_PROGRESS` a client reading `DescribeAutoScalingGroups` finds the in-service count
  held at `DesiredCapacity - MaxBatchSize` once per batch, never below `MinInstancesInService`
  and never above the capacity the group holds, and the leg ends `UPDATE_COMPLETE` with every
  pre-update instance replaced, the group pinned to the new launch template version and every
  instance it holds `running` at `ec2:DescribeInstances`;
* the next `UpdateStack`, whose replacements report their own bootstrap failed, is cancelled and
  ends `UPDATE_ROLLBACK_COMPLETE` with the prior launch template version restored, the group back
  at its declared capacity and a stack event of the group blaming the signal.

The replay verdict for this check is no longer the `Timeout` this issue carries as its key
(`_update_and_sample#17 time.sleep(interval_s)`, the harness killing the check inside the
sampling sleep): it is now `run#21 AssertionError assert len(samples) >= min_samples` — "only 4
samples were taken across a 3-batch rolling update; at least 9 are needed before the observed
minimum in-service count means anything" — a LATER line, which is only reachable once the create
leg AND the first update leg have both reached terminal statuses. That is the progress this
report says is absent.

What that remaining assertion asks for cannot be given to it. The check samples the group every
10 s while the stack reports the update in flight and refuses to grade the dip until it holds 9
samples, i.e. at least 80 s of sampling in the SECOND leg alone, before the create leg and the
third leg are counted at all; the replay kills every check at 60 s of wall clock ("Check timed
out after 60.0s"). So a pace long enough to be sampled 9 times is a pace that reproduces exactly
the timeout THIS issue was filed for, and a pace that settles inside the ceiling cannot produce 9
samples — the two open reports of this one check ask for opposite things, and the harness budget
decides which is reachable. The same arithmetic already closed
`issues/things-that-now-work/20261206T004053Z-autoscaling-a-launch-under-two-ec2-instance-launching.md`
(a 120 s absent-effect window against the 60 s ceiling) and
`issues/things-that-now-work/20261204T200606Z-opensearch-2-net-new-causes-the-createindex-getindex.md`
(a 300 s sampling window).

So this report is closed on EVIDENCE rather than on a behaviour change. The pacing itself — the
batch sizing, the per-batch hold a reader can find and the bound the whole replacement settles
inside — is pinned by
`services/service-com-amazonaws-cloudformation-cloudformation/tests/all/rolling_update_pacing.rs`,
the per-batch signal gating by `tests/all/signalling_instance_gates.rs`, the capacity a batch
borrows by `tests/all/rolling_update_borrowed_capacity.rs`, and the status an instance's boot
configuration computes by `tests/all/computed_instance_signal_status.rs`. The leg that was
covered nowhere is the recorded check's OWN shape, which
`services/service-com-amazonaws-cloudformation-cloudformation/tests/all/rolling_update_parameter_revisions.rs`
(added with this resolution) drives end to end: the revision stated by a template PARAMETER the
instances' boot configuration reads rather than by new template text, in both ways an update
states one (the body submitted again, and the stack's own template reused under
`UsePreviousTemplate`), over two group shapes (three instances replaced one at a time, four
replaced two at a time), launching from the AMI a client resolves the way the check does — the
newest available Amazon-owned AL2023 `x86_64` image `ec2:DescribeImages` reports.
