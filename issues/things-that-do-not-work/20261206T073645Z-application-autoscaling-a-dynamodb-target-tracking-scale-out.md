Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling.target-tracking-policy-scales-out-table-capacity
Issue-Shape-Id: com.amazonaws.applicationautoscaling#AnyScaleFrontendService
Issue-Key: application-autoscaling.target-tracking-policy-scales-out-table-capacity|run#23|AssertionError|assert newest['Description'] == 'Setting read capacity units to 10.', (
Issue-Commit: 3c4e33e4512e980e0762deb260de26d4692a20f8

# application-autoscaling: a DynamoDB target-tracking scale-out under saturating load resolves to 3 read capacity units instead of the registered MaxCapacity of 10

> _Note: this issue was identified against the code base at commit `3c4e33e4512e980e0762deb260de26d4692a20f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeScalingActivities

## Description
One net-new root cause in the capacity a TargetTrackingScaling policy resolves for a `dynamodb:table:ReadCapacityUnits` target under a load that saturates the tracked metric: the policy fires and does move capacity, and the activity it records is well-formed (it names a capacity, so this is NOT the 'Attempting to scale due to alarm triggered' wording defect), but the capacity it resolves is far below the one the measured load implies and below the registered MaxCapacity it should be clamped to.

Related but NOT covering: open issue 20261205T215248Z-application-autoscaling-alarm-driven-scaling-records-a-spurious.md and 20261205T182007Z-application-autoscaling-ecs-application-autoscaling-2-net-new-causes-step-scaling.md both describe the activity DESCRIPTION being replaced by the not-scaled placeholder text, and neither carries this check id as a replay key. Here the Description is correctly rendered as `Setting read capacity units to <N>.`; the defect is the VALUE of <N> (the capacity the control loop resolved), so it is filed separately.

Cause 1 of 1: a target-tracking policy on DynamoDBReadCapacityUtilization with TargetValue=40 on a target registered Min=1/Max=10 resolves its scale-out to 3 read capacity units while the read load far exceeds the target, instead of resolving to the registered MaxCapacity of 10.
  AWS:      Smithy (com.amazonaws.applicationautoscaling): `TargetTrackingScalingPolicyConfiguration.TargetValue` (required) is "The target value for the metric … if the metric is CPU utilization, then the target value is a percent value that represents how much of the CPU can be used before scaling out"; `ScalingActivity.Description` (required) is "A simple description of what action the scaling activity intends to accomplish". The AWS Application Auto Scaling User Guide (target tracking scaling policies) states the service "scales the capacity to keep the metric at, or close to, the specified target value", and that "Application Auto Scaling will not scale capacity to values that are outside of the minimum and maximum range" of the registered scalable target. For the `DynamoDBReadCapacityUtilization` predefined metric the tracked series is AWS/DynamoDB `ConsumedReadCapacityUnits`, Sum, 60 s, and the target is a percentage of the provisioned capacity, so the capacity the policy asks for is `ceil(Sum_consumed_over_period / (TargetValue% * period))` — i.e. `ceil(Sum / 24)` for TargetValue=40 and a 60 s period — then CLAMPED into [MinCapacity, MaxCapacity]. With a provisioned capacity of 1 RCU and several concurrent strongly-consistent readers the per-minute consumed sum is many hundreds of units, so the quotient exceeds 10 and the clamp pins it at MaxCapacity=10: the recorded activity reads the template `Setting read capacity units to <N>.` — fixed text `Setting read capacity units to `, then <N> = the capacity actually set (here the MaxCapacity the clamp produced), then `.` — and DescribeTable reports ProvisionedThroughput.ReadCapacityUnits == 10 with WriteCapacityUnits untouched. (The specific numbers 40/1/10 are this check's request values filling that rule; the requirement is the rule, not the numbers.)
  Emulator: the policy fires and records a Successful scaling activity whose Description is `'Setting read capacity units to 3.'` — a capacity of 3, i.e. the control loop resolved a measured consumed sum of only ~48–72 units per period while four reader threads were saturating a 1-RCU table, so the resolved capacity never reaches (and is never clamped to) the registered MaxCapacity of 10. Hypothesis: the measurement the loop reads understates the consumed read capacity actually served — either the AWS/DynamoDB `ConsumedReadCapacityUnits` series this emulator publishes undercounts/averages instead of summing the strongly-consistent reads served, or the evaluated datapoint is a partial (not-yet-complete) 60 s period whose Sum is a fraction of the per-minute rate — so `measured / (TargetValue%*period)` lands at 3 instead of a value past the ceiling. The arithmetic and the clamp themselves are present (state.rs `target_tracking_capacity`), so the divergence is in what `measured` is fed, not in the formula's shape.
  Why:      a client that relies on target tracking to absorb load gets a resource left at a fraction of the capacity it registered for. The table serves 3 RCU against a load needing 10, so requests keep being throttled and the metric keeps breaching while the service reports a Successful scale-out; a client reading DescribeScalingActivities is told the policy acted and settled, and a client reading DescribeTable sees a provisioned throughput that neither matches the policy's target nor the MaxCapacity bound. Any test or runbook asserting "target tracking under saturating load pins the resource at MaxCapacity" — the documented behaviour of the clamp — fails against the emulator.
  Fix:      the target-tracking control-loop input in this service's policy-execution path, i.e. the measurement handed to the capacity resolver (and, if the series is the problem, the DynamoDB-side publication of the consumed-capacity series it reads), not the activity serializer: the resolved capacity must be computed from the consumed-units Sum over a full alarm period for the tracked series and then clamped into the target's current Min/MaxCapacity, so a load exceeding the target by many multiples resolves to MaxCapacity. Components: services/service-com-amazonaws-applicationautoscaling-anyscalefrontendservice/src/state.rs (`target_tracking_capacity`, `tracked_series`, the `PREDEFINED_METRICS` row for `DynamoDBReadCapacityUtilization`) and services/service-com-amazonaws-applicationautoscaling-anyscalefrontendservice/src/state/policy_execution.rs (the invocation pass that reads the breach measurement, computes the capacity and clamps it before setting the resource's capacity); reported by src/ops/describe_scaling_activities.rs.
  Traces:   failing check application-autoscaling.target-tracking-policy-scales-out-table-capacity.

## Evidence
Check `application-autoscaling.target-tracking-policy-scales-out-table-capacity` (dynamodb namespace, ScalableDimension dynamodb:table:ReadCapacityUnits, MinCapacity=1, MaxCapacity=10, PolicyType=TargetTrackingScaling, PredefinedMetricType=DynamoDBReadCapacityUtilization, TargetValue=40.0, ScaleOutCooldown=0, ScaleInCooldown=0; four threads issuing ConsistentRead GetItem against a 512-byte item on a table provisioned at 1 RCU / 1 WCU):

  Expected (AWS): the newest scaling activity for the target has
    Description == 'Setting read capacity units to 10.'   (template 'Setting read capacity units to <N>.' with <N> = the capacity set, which the clamp pins at the registered MaxCapacity because measured/(40% * 60 s) far exceeds 10)
    Cause == 'monitor alarm <TargetTracking-...-AlarmHigh-...> in state ALARM triggered policy <policy>'
  and DescribeTable then reports ProvisionedThroughput.ReadCapacityUnits == 10, WriteCapacityUnits == 1.

  Actual (emulator): the newest scaling activity has
    Description == 'Setting read capacity units to 3.'
  AssertionError (check_application_autoscaling_target_tracking_policy_scales_out_table_capacity.py:150): "scale-out activity described itself as 'Setting read capacity units to 3.'; real AWS resolves a 40% target under saturating load to the MaxCapacity of 10 and says \"Setting read capacity units to 10.\""

Notes on what is and is not a requirement: the alarm name suffix, the generated table/policy names and the resource id are per-run values and are not part of the requirement. The requirement is (a) the capacity the control loop resolves from the measured consumed-units Sum against TargetValue, (b) the clamp into the registered Min/MaxCapacity window, and (c) the activity Description naming that capacity. Capacity 3 is reachable only from a measured per-period Sum of roughly 48–72 consumed read units (ceil(Sum/24) == 3), far below what the applied read load consumes, which is why the ceiling is never reached.

The write dimension was not asserted before the failure, and the registered bounds (1, 10) were not re-checked, so this issue is grounded only in the resolved read capacity and the activity that reports it.

## Steps to Reproduce
1. CreateTable with BillingMode=PROVISIONED and ProvisionedThroughput {ReadCapacityUnits: 1, WriteCapacityUnits: 1}; wait for TableStatus ACTIVE and PutItem one small item.
2. Start several concurrent threads issuing GetItem on that item with ConsistentRead=true, so the table's consumed read capacity stays far above 40% of 1 provisioned RCU.
3. RegisterScalableTarget: ServiceNamespace=dynamodb, ResourceId=table/<table>, ScalableDimension=dynamodb:table:ReadCapacityUnits, MinCapacity=1, MaxCapacity=10.
4. PutScalingPolicy: PolicyType=TargetTrackingScaling with TargetTrackingScalingPolicyConfiguration {TargetValue: 40.0, PredefinedMetricSpecification: {PredefinedMetricType: DynamoDBReadCapacityUtilization}, ScaleOutCooldown: 0, ScaleInCooldown: 0}. Note the single '-AlarmHigh-' alarm it mints.
5. Poll DescribeScalingActivities for that ResourceId/ScalableDimension until an activity appears, and read the newest one.
   Observed: Description == 'Setting read capacity units to 3.'
   Expected (AWS): Description == 'Setting read capacity units to 10.' — the capacity the measured consumed-units load resolves to, clamped to the registered MaxCapacity.
6. DescribeTable and read ProvisionedThroughput.
   Observed: read capacity settles at 3 (not the ceiling).
   Expected (AWS): ReadCapacityUnits == 10 with WriteCapacityUnits still 1, and the registered scalable-target bounds still (1, 10).
