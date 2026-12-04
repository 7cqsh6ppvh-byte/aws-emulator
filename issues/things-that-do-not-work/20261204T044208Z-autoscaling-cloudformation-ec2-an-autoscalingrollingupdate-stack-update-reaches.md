Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal
Issue-Key: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal|run#21|AssertionError|assert len(samples) >= min_samples, (
Issue-Commit: 3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085

# autoscaling__cloudformation__ec2: an AutoScalingRollingUpdate stack update reaches UPDATE_COMPLETE in ~30 s, so no per-batch replacement is ever observable at the group

> _Note: this issue was identified against the code base at commit `3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
Cause 1 of 1: a CloudFormation stack update that must be carried out as an AutoScalingRollingUpdate (MaxBatchSize=1, MinInstancesInService=1, signal-gated) is driven to a terminal UPDATE_COMPLETE almost immediately, instead of progressing one held batch at a time.

AWS: UpdateStack is not where this is modelled — Smithy: cloudformation UpdateStack input carries StackName/TemplateBody/Parameters/Capabilities/... and no UpdatePolicy member (checked with smithy_query on services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json); UpdatePolicy is a template-level attribute, and CloudFormation's SignalResource (also modelled, Status=SUCCESS|FAILURE) is the gate it waits on. So the model says nothing and this is AWS's documented template behavior plus recorded behavior only: when the AWS::AutoScaling::AutoScalingGroup's LaunchTemplate version changes, CloudFormation replaces the group's instances in batches of at most MaxBatchSize, and with WaitOnResourceSignals it HOLDS each batch until that batch's new instances send their resource signals (and MinSuccessfulInstancesPercent is met) before starting the next batch. On a 3-instance group with MaxBatchSize=1 that is three sequential terminate→launch→wait-for-signal cycles, which takes minutes and makes the group's InService count dip to DESIRED-MaxBatchSize (3-1=2) while each batch is held, never surging above DesiredCapacity.

Emulator: the update goes terminal before the rolling progression can be observed at all. The check starts the update and samples DescribeAutoScalingGroups' InService set every 10 s until the stack status is terminal; the emulator produced only 4 samples (~30 s of wall clock) before DescribeStacks reported UPDATE_COMPLETE, against the 9 samples the check requires before an observed minimum means anything: "only 4 samples were taken across a 3-batch rolling update; at least 9 are needed before the observed minimum in-service count means anything." The earlier legs did pass (CREATE_COMPLETE with 3 InService instances, then UPDATE_COMPLETE), so the emulator accepts the UpdatePolicy template and reports success — it just does not spend any time replacing instances batch by batch. Hypothesis: the update is applied to the group atomically (new launch template version pinned, instances swapped or left in place in one step) with no per-batch hold and no WaitOnResourceSignals wait, so the capacity dip the policy guarantees never exists to be seen.

Why: a client uses AutoScalingRollingUpdate precisely to assert that a deploy is capacity-preserving — that at most MaxBatchSize instances leave service at a time, that MinInstancesInService is never breached, and that a batch that fails to signal stops the update. Against this emulator every such deploy returns UPDATE_COMPLETE instantly, so a template whose batching is wrong (too large a batch, launch-before-terminate surge, signals ignored) is indistinguishable from a correct one, and a deployment-safety regression in the user's template passes CI.

Fix: the CloudFormation stack-update engine's AWS::AutoScaling::AutoScalingGroup update path — the UpdatePolicy/AutoScalingRollingUpdate executor (batch sizing, per-batch terminate→launch ordering, WaitOnResourceSignals/MinSuccessfulInstancesPercent gating against SignalResource) and the Auto Scaling group state it drives, so the group's Instances LifecycleState transitions are observable through DescribeAutoScalingGroups while the stack is UPDATE_IN_PROGRESS.

Traces: autoscaling__cloudformation__ec2.cfn-rolling-update-honours-max-batch-size-then-rolls-back-on-a-failed-signal (AssertionError at the sampling-adequacy precondition, before the floor/ceiling and rollback legs could be graded).

## Evidence
Expected (AWS): the Generation=1→2 stack update is executed as 3 batches of 1; DescribeAutoScalingGroups shows the InService count dip to exactly 2 while each batch is held and return to 3, the whole update taking minutes, and the sampling loop therefore collects well over 9 samples before DescribeStacks reports UPDATE_COMPLETE.

Actual (emulator): only 4 samples (10 s apart, ~30 s total) were collected before the stack status was already terminal UPDATE_COMPLETE. Check output: "AssertionError: only 4 samples were taken across a 3-batch rolling update; at least 9 are needed before the observed minimum in-service count means anything. The update finished faster than expected -- widen the sampling, do not trust this run." The preceding assertions passed, i.e. CREATE_COMPLETE held 3 InService instances and the update ended UPDATE_COMPLETE — only the staged, batch-wise execution is missing.

## Steps to Reproduce
1. Create a stack from a template with an AWS::AutoScaling::AutoScalingGroup (DesiredCapacity=3, Min/MaxSize covering it) whose LaunchTemplate UserData sends cfn-signal, a CreationPolicy requiring 3 signals, and UpdatePolicy.AutoScalingRollingUpdate with MaxBatchSize=1, MinInstancesInService=1, WaitOnResourceSignals=true, MinSuccessfulInstancesPercent=100. Wait for CREATE_COMPLETE.
2. Call UpdateStack with the same template and a parameter change that rewrites UserData (new launch template version), so the group's LaunchTemplate property changes.
3. While the stack is updating, poll DescribeAutoScalingGroups every 10 s and record the count of Instances with LifecycleState == InService, until DescribeStacks reports a terminal status.
4. Observe the stack reaches UPDATE_COMPLETE after ~3 polls (~30 s) with no dip to 2 observable; AWS needs minutes and shows the held dip for each of the 3 batches.
