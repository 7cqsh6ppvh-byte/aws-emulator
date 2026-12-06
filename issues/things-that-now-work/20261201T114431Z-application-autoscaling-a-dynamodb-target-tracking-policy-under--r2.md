Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling.target-tracking-policy-scales-out-table-capacity
Issue-Shape-Id: com.amazonaws.applicationautoscaling#AnyScaleFrontendService
Issue-Key: application-autoscaling.target-tracking-policy-scales-out-table-capacity|run#23|AssertionError|assert newest['Description'] == 'Setting read capacity units to 10.', (
Issue-Commit: aa65da606b7bcdda8df761363c2aa8a7b93010ad

# application-autoscaling: a DynamoDB target-tracking policy under saturating read load still resolves to a small fixed capacity (3) instead of the proportional value clamped at MaxCapacity

> _Note: this issue was identified against the code base at commit `aa65da606b7bcdda8df761363c2aa8a7b93010ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutScalingPolicy

## Description
One net-new cause in the application-autoscaling target-tracking evaluator as it drives the dynamodb:table:ReadCapacityUnits dimension. Note: 20261125T185133Z-application-autoscaling-a-dynamodb-target-tracking-policy-under.md is marked FIXED for this same symptom, but the check still fails with the identical value, so the cause is still live in the current build; it is re-filed here as a defect, not as a refusal.

Cause 1 of 1: when the tracked utilization metric sits far above TargetValue, the emulator moves the scalable dimension to a small value unrelated to the proportional result, instead of the proportional new capacity clamped to the registered MaxCapacity. Failing check: application-autoscaling.target-tracking-policy-scales-out-table-capacity.

AWS: Smithy (com.amazonaws.applicationautoscaling#AnyScaleFrontendService) — PutScalingPolicy.TargetTrackingScalingPolicyConfiguration.TargetValue (required double MetricScale, 'The target value for the metric'), PredefinedMetricSpecification.PredefinedMetricType = DynamoDBReadCapacityUtilization, ScaleOutCooldown/ScaleInCooldown (both 0 here, so no cooldown timer participates), DisableScaleIn default false; DescribeScalingActivities returns ScalingActivity with required members Description ('A simple description of what action the scaling activity intends to accomplish'), Cause, ScalableDimension and ServiceNamespace. The model states no control algebra, so for the arithmetic this is recorded behavior only: AWS's target-tracking controller is proportional — the new capacity is the current capacity scaled by (observed metric / TargetValue), rounded up, then clamped into the registered [MinCapacity, MaxCapacity]. With 1 provisioned RCU, TargetValue 40.0 (so the AlarmHigh threshold is 0.40 * 60 * 1 = 24 consumed units per minute) and four concurrent strongly-consistent readers delivering several hundred consumed units per minute, the proportional result is many times the registered MaxCapacity, so AWS clamps to MaxCapacity. The resulting single scale-out activity reports Description 'Setting read capacity units to <N>.' — fixed text 'Setting read capacity units to ' + '.' with N the capacity resolved from the target's registered MaxCapacity in state — and Cause 'monitor alarm <alarmName> in state ALARM triggered policy <policyName>' — fixed text 'monitor alarm ', ' in state ALARM triggered policy ', with the AlarmHigh name minted by PutScalingPolicy and the request's PolicyName substituted. DescribeTable then reports ProvisionedThroughput.ReadCapacityUnits equal to that clamped capacity with WriteCapacityUnits untouched, and DescribeScalableTargets still reports the registered Min/MaxCapacity unchanged (dynamic scaling moves resource capacity, never the registered bounds).

Emulator: the AlarmHigh does breach and exactly one scaling activity is produced, but it reports Description 'Setting read capacity units to 3.' for a target registered MinCapacity=1 / MaxCapacity=10 under a load that saturates 1 RCU many times over. 3 is neither the proportional result (which exceeds 10) nor the MaxCapacity clamp (10). Hypothesis: the evaluator applies a fixed or additive bump off the current capacity (e.g. a small constant multiplier/step) rather than computing current_capacity * observed_metric / TargetValue, so the magnitude of the breach is discarded before the clamp.

Why: a client that sizes a provisioned DynamoDB table with target tracking gets a table left massively under-provisioned under exactly the load the policy exists to absorb — reads keep throttling while the policy reports success — and the activity ledger understates the capacity AWS would have applied. Capacity-planning, throttle-recovery and any test asserting that a saturating load drives the dimension to its configured ceiling all read wrong.

Fix: the target-tracking evaluator in the application-autoscaling scaling engine — specifically the component that computes a new capacity from TargetValue and the observed tracked metric before the [MinCapacity, MaxCapacity] clamp, and the activity Description it records. Not the clamp and not the alarm wiring: the alarm breach, the activity record, the Cause text and the dimension/namespace fields are all produced correctly.

Traces: application-autoscaling.target-tracking-policy-scales-out-table-capacity.

## Evidence
Expected (AWS): PROVISIONED table with ReadCapacityUnits=1/WriteCapacityUnits=1, RegisterScalableTarget(ServiceNamespace='dynamodb', ResourceId='table/<name>', ScalableDimension='dynamodb:table:ReadCapacityUnits', MinCapacity=1, MaxCapacity=10), PutScalingPolicy TargetTrackingScaling with TargetValue=40.0 on DynamoDBReadCapacityUtilization and both cooldowns 0, driven by four concurrent strongly-consistent readers. The newest DescribeScalingActivities entry carries Description 'Setting read capacity units to 10.' (10 = the registered MaxCapacity, because the proportional result exceeds it), Cause 'monitor alarm <the single -AlarmHigh- alarm minted by PutScalingPolicy> in state ALARM triggered policy <PolicyName>', ScalableDimension 'dynamodb:table:ReadCapacityUnits', ServiceNamespace 'dynamodb'. DescribeTable then reports ProvisionedThroughput ReadCapacityUnits=10, WriteCapacityUnits=1, and DescribeScalableTargets still reports MinCapacity=1 / MaxCapacity=10.

Actual (emulator): the newest scaling activity reports Description 'Setting read capacity units to 3.'
AssertionError (check_application_autoscaling_target_tracking_policy_scales_out_table_capacity.py line 150): "scale-out activity described itself as 'Setting read capacity units to 3.'; real AWS resolves a 40% target under saturating load to the MaxCapacity of 10 and says \"Setting read capacity units to 10.\"". Response was HTTP 200 in both cases — this is a wrong value, not a refusal.

What is a requirement vs. a per-run value: the fixed text 'Setting read capacity units to ' + '.' is a requirement, and the number in it must be the capacity resolved from TargetValue, the observed metric and the registered MaxCapacity. The table name, policy name, alarm UUID, activity id and timestamps are per-run values and are not requirements.

## Steps to Reproduce
1. CreateTable with BillingMode=PROVISIONED and ProvisionedThroughput {ReadCapacityUnits: 1, WriteCapacityUnits: 1}; poll DescribeTable until TableStatus=ACTIVE, then PutItem one item {pk: 'hot', payload: 512 bytes}.
2. Start four threads issuing GetItem(ConsistentRead=True) on that item in a tight loop (saturating load, hundreds of consumed read units per minute against 1 provisioned RCU).
3. RegisterScalableTarget(ServiceNamespace='dynamodb', ResourceId='table/<name>', ScalableDimension='dynamodb:table:ReadCapacityUnits', MinCapacity=1, MaxCapacity=10).
4. PutScalingPolicy(PolicyName=<name>, PolicyType='TargetTrackingScaling', TargetTrackingScalingPolicyConfiguration={TargetValue: 40.0, PredefinedMetricSpecification: {PredefinedMetricType: 'DynamoDBReadCapacityUtilization'}, ScaleOutCooldown: 0, ScaleInCooldown: 0}); note the single '-AlarmHigh-' alarm in the response's Alarms.
5. Poll DescribeScalingActivities(ServiceNamespace='dynamodb', ResourceId='table/<name>', ScalableDimension='dynamodb:table:ReadCapacityUnits') until an activity appears and read Description: AWS says 'Setting read capacity units to 10.' (the MaxCapacity clamp); the emulator says 'Setting read capacity units to 3.'
6. Poll DescribeTable: AWS converges ProvisionedThroughput.ReadCapacityUnits to 10 with WriteCapacityUnits left at 1; the emulator stops at 3.
