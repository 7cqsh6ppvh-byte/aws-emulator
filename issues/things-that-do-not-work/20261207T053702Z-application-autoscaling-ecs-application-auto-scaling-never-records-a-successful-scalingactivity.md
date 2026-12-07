Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops application-autoscaling__ecs.two-policies-triggered-together-scale-by-the-largest-not-the-sum
Issue-Key: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops|run#45|AssertionError|assert 1 <= len(scaled) <= 6, (
Issue-Key: application-autoscaling__ecs.two-policies-triggered-together-scale-by-the-largest-not-the-sum|_arbitrate#22|AssertionError|assert successful, (
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# Application Auto Scaling never records a Successful ScalingActivity after a policy moves ECS desiredCount

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeScalingActivities

## Description
Cause 1 of 1: when a scaling policy on ecs:service:DesiredCount actually changes capacity, the emulator's DescribeScalingActivities never reports an activity whose StatusCode is `Successful`. Failing check ids: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops, application-autoscaling__ecs.two-policies-triggered-together-scale-by-the-largest-not-the-sum.

AWS: Smithy (application-autoscaling): ScalingActivity.StatusCode targets ScalingActivityStatusCode, a required enum whose values are Pending | InProgress | Successful | Overridden | Unfulfilled | Failed; ScalingActivity.Description is "A simple description of what action the scaling activity intends to accomplish" and Cause is "A simple description of what caused the scaling activity to happen", both required, with EndTime set when the activity has finished. A policy execution that completes its capacity change therefore terminates in StatusCode=Successful: real AWS records at least the alarm-triggered wrapper activity (Description of the form "Attempting to scale due to alarm triggered", Cause naming the policy ARN/alarm) reaching `Successful`, alongside the sizing activity whose Description is the fixed text "Setting desired count to <N>." where <N> is the new desired count the policy computed. Only Overridden/Unfulfilled/Failed describe an activity that did NOT complete as intended, and Pending/InProgress are transient.

Emulator: after the controller has already moved ECS desiredCount (confirmed independently through ecs:DescribeServices), DescribeScalingActivities for the same ResourceId returns activities none of which carry StatusCode=Successful. In the target-tracking check the only activity present is the one with Description "Setting desired count to <N>." (count 0 of StatusCode=Successful); in the two-policies arbitration check the activity list is likewise non-empty and attributable to the winning policy but contains no Successful entry even though desiredCount moved to the arbitrated value. The emulator appears to leave every recorded activity in a non-terminal/other status and to omit the alarm-triggered wrapper activity that AWS settles to Successful.

Why: the documented way to confirm a scaling action finished is to poll DescribeScalingActivities for a terminal StatusCode. A client (console, operator script, autoscaling test harness) that waits for Successful waits forever, and one that classifies non-Successful terminal codes as trouble sees a healthy, converged scaling action reported as a failed or stuck one. Activity history is also the audit record of why capacity changed, so attribution and post-mortems read wrongly.

Fix: the policy-execution/alarm-handling path in the application-autoscaling service that appends ScalingActivity records and the DescribeScalingActivities serializer that reports them — an activity must be transitioned to the terminal Successful status (with EndTime) once the capacity change it describes has been applied to the target, and the alarm-triggered wrapper activity must be recorded alongside the "Setting desired count to <N>." sizing activity.

Traces: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops (assertion: "DescribeScalingActivities reports 0 successful activities reaching desiredCount 8 from 2: ['Setting desired count to 8.']"), application-autoscaling__ecs.two-policies-triggered-together-scale-by-the-largest-not-the-sum (assertion: "leg 1: DescribeScalingActivities has no successful activity even though desiredCount moved to 14").

## Evidence
Expected (AWS): after a target-tracking or step policy has moved ecs:service:DesiredCount, DescribeScalingActivities(ServiceNamespace='ecs', ResourceId='service/<cluster>/<service>') returns at least one ScalingActivity with StatusCode='Successful' (the alarm-triggered wrapper), plus the sizing activity whose Description is "Setting desired count to <N>." for the new count N.

Actual (emulator):
- target-tracking check: AssertionError: DescribeScalingActivities reports 0 successful activities reaching desiredCount 8 from 2: ['Setting desired count to 8.']. At least one is required (something must have moved capacity).
- two-policies check: AssertionError: leg 1: DescribeScalingActivities has no successful activity even though desiredCount moved to 14.

Smithy: ScalingActivityStatusCode = [Pending, InProgress, Successful, Overridden, Unfulfilled, Failed]; ScalingActivity.StatusCode required; ScalingActivity.EndTime = "The Unix timestamp for when the scaling activity ended."

## Steps to Reproduce
1. Build and boot the emulator.
2. Create an ECS cluster and a service with desiredCount 2; RegisterScalableTarget on ServiceNamespace='ecs', ResourceId='service/<cluster>/<service>', ScalableDimension='ecs:service:DesiredCount', MinCapacity 1, MaxCapacity 20.
3. PutScalingPolicy with a TargetTrackingScaling policy using a CustomizedMetricSpecification (or two StepScaling policies plus CloudWatch alarms, as in the arbitration check) and drive the metric so the policy must scale out.
4. Poll ecs:DescribeServices and observe desiredCount move off 2 to the new count.
5. Call application-autoscaling:DescribeScalingActivities(ServiceNamespace='ecs', ResourceId='service/<cluster>/<service>') and observe that no returned activity has StatusCode='Successful' (only the "Setting desired count to <N>." record in a non-terminal status), while real AWS reports a Successful alarm-triggered activity.
