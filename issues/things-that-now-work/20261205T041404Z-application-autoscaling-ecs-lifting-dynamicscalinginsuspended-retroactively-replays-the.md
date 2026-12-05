Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch
Issue-Key: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch|run#48|AssertionError|assert held == after_out['subject'], (
Issue-Commit: 80a45841d219d697eba6fc68db7cb6c004dfb212

# application-autoscaling__ecs: lifting DynamicScalingInSuspended retroactively replays the scale-in withheld while suspended — ECS desiredCount drops with no fresh alarm transition

> _Note: this issue was identified against the code base at commit `80a45841d219d697eba6fc68db7cb6c004dfb212`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterScalableTarget

## Description
Cause 1 of 1: resuming a suspended scaling dimension replays a stale breach instead of only honouring breaches observed after the resume.

Failing check: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch

AWS: Smithy (com.amazonaws.applicationautoscaling, AnyScaleFrontendService) models RegisterScalableTarget.SuspendedState as a structure "Specifies whether the scaling activities for a scalable target are in a suspended state.", whose member DynamicScalingInSuspended is documented "Whether scale in by a target tracking scaling policy or a step scaling policy is suspended. Set the value to true if you don't want Application Auto Scaling to remove capacity when a scaling policy is triggered. The default is false." The model describes the flag as gating the scaling activity at the moment a policy is triggered; it does not model any queue of withheld actions. Recorded behavior (real AWS, this check's measurement) shows what resuming does: when DynamicScalingInSuspended is set back to false while the scale-in CloudWatch alarm is still sitting in the SAME ALARM state it held during the suspension, with no new OK->ALARM transition, AWS performs NO scaling and records NO scaling activity — neither a Successful one nor a not-scaled one. Capacity only moves again after a FRESH OK->ALARM transition on the resumed target, at which point the step adjustment is delivered normally. The symmetric rule holds for the scheduled dimension: lifting ScheduledScalingSuspended "only evaluates scheduled actions whose execution time has not yet passed", so an action whose instant already passed during the suspension is not run.

Emulator: with the ECS scalable target (ServiceNamespace=ecs, ScalableDimension=ecs:service:DesiredCount) held at the capacity it reached during the suspension (recorded run: desiredCount 11), and the scale-in alarm continuously in ALARM across the suspension, a RegisterScalableTarget call carrying SuspendedState={DynamicScalingInSuspended: false, ScheduledScalingSuspended: false} is itself treated as a scaling trigger / replays the invocation that was withheld. Within the 60 s dead window after the resume the subject's DescribeServices reports desiredCount already moved by the scale-in step adjustment (recorded run: 11 -> 8, i.e. the -3 step), with no fresh alarm transition in between. The check asserts the held capacity is unchanged over that window and fails: "leg 4a: the subject reports desiredCount 8 within 60s of resuming DynamicScalingInSuspended, expected still 11." The same leg also requires DescribeScalingActivities to gain no entries in that window.

Why: a client that suspends scale-in during a maintenance or load window and then resumes it gets its fleet resized the instant it resumes, driven by a breach that is stale by however long the suspension lasted — exactly the production failure the flag exists to prevent. Capacity is removed without any current metric breach justifying it, and the activity log either shows a scaling action the client never caused or shows none at all while capacity moved.

Fix: the scalable target's suspension state handling in the Application Auto Scaling scaling engine. Clearing a SuspendedState flag via RegisterScalableTarget must only update the stored flag; it must not enqueue, drain or re-dispatch policy invocations withheld while the flag was set, and must not emit a scaling activity of its own. After a resume, scale-in may only run on a policy invocation arising from an alarm state transition observed AFTER the resume (and a resumed scheduled dimension must skip actions whose execution time has already passed). Equivalently, withheld invocations must be dropped at the moment they are declined, not buffered.

Traces: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch (leg 4a). Related but distinct open issues, neither of which covers this: 20261130T200003Z-application-autoscaling-ecs-a-scaling-action-records-only.md (missing companion "Attempting to scale" activity) and 20261130T000018Z-application-autoscaling-cloudwatch-ec2-e-application-autoscaling-a-step-scaling-policy-whose-alarm--r3.md (a continuing ALARM never applying the next step after Cooldown).

## Evidence
Expected (real AWS): after RegisterScalableTarget(SuspendedState={DynamicScalingInSuspended:false, ScheduledScalingSuspended:false}) on the ECS target, with the scale-in alarm unchanged in ALARM, DescribeServices keeps reporting the capacity held at the resume for at least the following 60 s, and DescribeScalingActivities (IncludeNotScaledActivities=True) gains zero entries. A later fresh OK->ALARM transition then moves desiredCount by the step adjustment.

Actual (emulator): desiredCount moves by the scale-in step adjustment within the dead window immediately after the resume, with no fresh alarm transition.

Assertion from the replay:
  AssertionError: leg 4a: the subject reports desiredCount 8 within 60s of resuming DynamicScalingInSuspended, expected still 11. The alarm sat in the SAME ALARM state it was already in before the resume, with no fresh transition -- an implementation that treats the resume CALL ITSELF as a trigger, or that replays every withheld invocation on resume, scales here and would be wrong: measured on real AWS, resuming does not retroactively replay a stale breach
  (check_application_autoscaling__ecs_suspended_scaling_dimensions_are_independent_not_one_switch.py line 784)

The values 11 and 8 are this run's capacities (start 8, +3 scale-out, -3 scale-in step); the requirement is that capacity does not change across the resume, not these particular numbers.

## Steps to Reproduce
1. Create an ECS cluster, task definition, service and a registered Application Auto Scaling scalable target (ServiceNamespace=ecs, ScalableDimension=ecs:service:DesiredCount, MinCapacity=1, MaxCapacity=40) at desiredCount 8.
2. PutScalingPolicy two StepScaling policies on the target: a scale-out one (+3) and a scale-in one (-3), each driven by its own CloudWatch alarm on a custom metric, with a nonzero Cooldown.
3. RegisterScalableTarget with SuspendedState={DynamicScalingInSuspended:true, DynamicScalingOutSuspended:false, ScheduledScalingSuspended:true}.
4. Drive the scale-out alarm OK->ALARM and let desiredCount rise to 11.
5. Drive the scale-in alarm OK->ALARM and confirm the scale-in is correctly WITHHELD (desiredCount stays 11); leave the scale-in alarm in ALARM.
6. RegisterScalableTarget with SuspendedState={DynamicScalingInSuspended:false, ScheduledScalingSuspended:false} and do NOT touch the alarms.
7. For the next 60 s poll ecs.describe_services for desiredCount and application-autoscaling.describe_scaling_activities (IncludeNotScaledActivities=True).
Expected: desiredCount stays 11 and no new activities appear. Observed: desiredCount becomes 8 inside that window.
