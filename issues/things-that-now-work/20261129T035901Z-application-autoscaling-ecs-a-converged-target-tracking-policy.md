Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops
Issue-Key: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops|run#40|AssertionError|assert len(set(readings)) == 1, (
Issue-Commit: 10322a510a5337f223dcfefadab30fe966ef8db2

# application-autoscaling__ecs: a converged target-tracking policy keeps scaling out to MaxCapacity instead of stopping when the metric sits at TargetValue

> _Note: this issue was identified against the code base at commit `10322a510a5337f223dcfefadab30fe966ef8db2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutScalingPolicy

## Description
Cause 1 of 1: the TargetTrackingScaling controller does not stop once the tracked metric reaches TargetValue — after landing on the correct proportional capacity it continues to scale out until it hits MaxCapacity, and holds there while the metric is exactly at target. Failing check: application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops.

AWS: Smithy (com.amazonaws.applicationautoscaling) models TargetTrackingScalingPolicyConfiguration.TargetValue (required, MetricScale/double) on PutScalingPolicy, documented as "The target value for the metric", and documents target tracking as a proportional controller that "adds or removes capacity as required to keep the metric at, or close to, the specified target value" (target-tracking-scaling-policy-overview). Concretely: with a metric of the form offered_load/capacity, a TargetValue of 50 and an offered load of 400, the controller's fixed point is capacity 8; once the metric is at (or acceptably near) the target, the AlarmHigh for the policy is no longer breaching, so the policy issues NO further scaling activity and capacity must remain unchanged for as long as the metric is held at the target. MaxCapacity (here 20) is a bound, not a destination — reaching it is only correct when the metric is still breaching at MaxCapacity. Scale-in is likewise only triggered when the metric is below the scale-in threshold, which it is not at the target. (The exact convergence point is "recorded behavior only" to within the band the check allows; what the model/docs state as the requirement is that a non-breaching metric produces no further activity.)

Emulator: with ScaleOutCooldown=0 and ScaleInCooldown=0, MinCapacity=1, MaxCapacity=20, a CustomizedMetricSpecification (Namespace sim2real/behav/application-autoscaling, MetricName ConvergenceUtilisation, Statistic Average, dimension ServiceName) and TargetValue 50.0, the emulator correctly moved ecs:service:DesiredCount from 2 to the fixed point 8, and then — with the metric stream still publishing 400/desiredCount, i.e. exactly 50.0 at capacity 8 — moved desiredCount again to 20 and pinned it there. ECS DescribeServices readings over the 120 s settle window were [8, 8, 20, 20, 20, 20]. No status or error code diverges here; every call returns HTTP 200. The divergence is the capacity value the engine writes: a converged, non-breaching target still produces scale-out activities, and the terminal value is MaxCapacity rather than the fixed point.

Why: a client that sizes an ECS service with target tracking gets the whole scalable range provisioned instead of the capacity the target implies — every target-tracking target eventually sits at MaxCapacity regardless of load. Cost models, capacity-planning tests and anything asserting "capacity tracks the metric" (or asserting that the engine goes quiet once the target is met) are wrong against the emulator, and tests for bound-limited behavior cannot be distinguished from tests for converged behavior because both answer MaxCapacity.

Fix: the target-tracking evaluation path of the Application Auto Scaling scaling engine — the component that, per policy evaluation, compares the tracked metric's Average against TargetValue, decides breach direction, and computes the new capacity. It must (a) treat a metric at/near TargetValue as non-breaching and emit no scaling activity, and (b) compute the new capacity proportionally (current_capacity * metric / TargetValue, rounded conservatively) clamped to [MinCapacity, MaxCapacity], rather than jumping to MaxCapacity on any remaining breach. Note this is adjacent to but distinct from the already-open issue 20261125T185133Z-application-autoscaling-a-dynamodb-target-tracking-policy-under.md (dynamodb namespace, scales to a small fixed capacity instead of proportionally); that one does not cover the ecs namespace running away to MaxCapacity and failing to stop at the target.

Traces: check application-autoscaling__ecs.target-tracking-converges-to-the-target-and-stops, leg 3 (freeze detector) — assertion at check_application_autoscaling__ecs_target_tracking_converges_to_the_target_and_stops.py:385.

## Evidence
Expected (real AWS): with offered load 400, TargetValue 50.0, Min 1 / Max 20 and both cooldowns 0, ECS desiredCount rises from 2 to the fixed point (capacity ~8, metric ~50.0) and then STOPS: six DescribeServices reads taken 20 s apart over the following 120 s all report the same desiredCount, strictly inside (1, 20), and no further scaling activity is recorded while the metric is held at the target.

Actual (emulator): desiredCount readings over the settle window were [8, 8, 20, 20, 20, 20]. The controller reached the correct value 8 and then scaled out again to MaxCapacity 20 while the tracked metric was 400/8 = 50.0, i.e. exactly TargetValue, and held 20 thereafter.

AssertionError raised by the check:
  "ECS desiredCount for 'sim2real-behav-aas-conv-svc-<id>' moved through [8, 8, 20, 20, 20, 20] over the 120s after it converged, while the metric was held at approximately the target value 50.0; a converged target tracking policy must stop, not oscillate"
(the service name and the run id in that message are per-run values; the requirement is the invariant that all readings are equal and are not MaxCapacity).

All HTTP responses in the check were 2xx; no error code is involved. The diverging observable is the desiredCount integer DescribeServices reports after convergence.

## Steps to Reproduce
1. ecs:CreateCluster, RegisterTaskDefinition (networkMode bridge, requiresCompatibilities EC2), CreateService with desiredCount=2, launchType EC2 (no container instances needed — the subject is the desiredCount integer).
2. Start a loop that every 10 s reads desiredCount via ecs:DescribeServices and cloudwatch:PutMetricData a value of 400/max(desiredCount,1) to namespace sim2real/behav/application-autoscaling, metric ConvergenceUtilisation, dimension ServiceName=<service>, Unit None, StorageResolution 1. Wait for >= 3 datapoints.
3. application-autoscaling:RegisterScalableTarget ServiceNamespace=ecs, ResourceId=service/<cluster>/<service>, ScalableDimension=ecs:service:DesiredCount, MinCapacity=1, MaxCapacity=20.
4. application-autoscaling:PutScalingPolicy PolicyType=TargetTrackingScaling with TargetValue=50.0, CustomizedMetricSpecification {MetricName=ConvergenceUtilisation, Namespace=sim2real/behav/application-autoscaling, Dimensions=[{ServiceName:<service>}], Statistic=Average}, ScaleOutCooldown=0, ScaleInCooldown=0.
5. Poll ecs:DescribeServices until desiredCount > 2, then until it lands in the band [4, 14] around the fixed point 8. It lands on 8.
6. Keeping the publisher running, read desiredCount six times at 20 s intervals.
   Expected: all six reads equal the converged value and are < MaxCapacity.
   Observed: [8, 8, 20, 20, 20, 20] — the engine scales out again to MaxCapacity 20 although the metric is at TargetValue.
