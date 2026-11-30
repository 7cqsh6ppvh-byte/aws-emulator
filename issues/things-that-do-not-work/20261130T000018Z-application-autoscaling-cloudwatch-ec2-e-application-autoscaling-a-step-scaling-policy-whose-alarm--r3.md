Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__cloudwatch__ec2__ecs__elbv2.step-scaling-continuing-alarm-adds-nothing-until-the-cooldown-ends
Issue-Key: application-autoscaling__cloudwatch__ec2__ecs__elbv2.step-scaling-continuing-alarm-adds-nothing-until-the-cooldown-ends|_poll_until#25|AssertionError|raise AssertionError(f'{description} not observed within {timeout_s}s; last saw {last!r}')
Issue-Commit: 31c984c214ceffdc5ca852ef7c8dc60c9ee5cc4c

# application-autoscaling: a step-scaling policy whose alarm STAYS in ALARM still never applies the next step after its Cooldown elapses — ECS desiredCount freezes at the first step (second recurrence of a closed fix)

> _Note: this issue was identified against the code base at commit `31c984c214ceffdc5ca852ef7c8dc60c9ee5cc4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutScalingPolicy

## Description
ONE root cause, grounded in the single failing check the suite report lists under `### application-autoscaling__cloudwatch__ec2__ecs__elbv2`, marked neither "ALREADY FILED" nor "OWNED by" an open issue.

SECOND RECURRENCE: the closed issues 20261110T220525Z-application-autoscaling-cloudwatch-ec2-e-application-autoscaling-a-step-scaling-policy-whose-alarm.md and 20261122T112017Z-application-autoscaling-cloudwatch-ec2-e-application-autoscaling-a-step-scaling-policy-whose-alarm--r2.md each carried exactly this check id and this replay key (`_poll_until#25|AssertionError|...not observed within {timeout_s}s; last saw {last!r}`) and were both closed as fixed; the check fails again with the identical assertion and the identical last-seen capacity, so neither fix held. The call under test is not refused — every API call in the check succeeds — so this is filed as a fresh cause rather than a reopened refusal.

Cause 1 of 1: an Application Auto Scaling StepScaling policy driven by a CloudWatch alarm that REMAINS in ALARM adds nothing once its Cooldown has elapsed; the scalable target's capacity stops at the first step and never advances toward MaxCapacity. Failing check id: application-autoscaling__cloudwatch__ec2__ecs__elbv2.step-scaling-continuing-alarm-adds-nothing-until-the-cooldown-ends

AWS:      Smithy (com.amazonaws.applicationautoscaling#AnyScaleFrontendService): PutScalingPolicy with PolicyType='StepScaling' and StepScalingPolicyConfiguration{AdjustmentType, MetricAggregationType, StepAdjustments[].{MetricIntervalLowerBound, ScalingAdjustment}, Cooldown}, where Cooldown is documented as "The amount of time, in seconds, to wait for a previous scaling activity to take effect. If not specified, the default value is 300". The model declares no alarm-invocation rule, so the invocation semantics are recorded behavior only (the check cites https://docs.aws.amazon.com/autoscaling/application/userguide/step-scaling-policy-overview.html): a CloudWatch alarm that stays in ALARM keeps re-invoking its AlarmActions periodically (about once a minute); an invocation that lands inside the policy's Cooldown window adds nothing, and the FIRST invocation after the Cooldown has elapsed from the previous activity's EndTime applies the next ScalingAdjustment, so capacity advances by one more step, clamped to the registered MaxCapacity. The second action is observable too: DescribeScalingActivities gains an activity whose Description is the fixed sentence "Setting desired count to <n>." — with <n> the new capacity taken from state — whose StartTime is at or after (first activity EndTime + Cooldown), and whose Cause names the invoking alarm and the policy. The alarm itself never leaves ALARM throughout (the check asserts no ALARM-origin transition in DescribeAlarmHistory). The suppress-then-resume rule is the requirement; the cooldown seconds, the step size and the min/max capacities are values taken from the request.

Emulator: the first step lands (ECS DescribeServices desiredCount moves 1 -> 2) and then nothing happens again. With the check publishing a breaching datapoint on every probe so the alarm is continuously in ALARM, desiredCount stays at the first-step value for the whole Cooldown + 150 s observation window and no second scaling activity is recorded: "AssertionError: the continuing alarm adding the next step after the 120s cooldown (alarm ALARM) not observed within 270.0s; last saw 2". Hypothesis: the policy is invoked only on an alarm state TRANSITION into ALARM, so a policy whose alarm merely remains in ALARM is never re-evaluated once the cooldown gate opens.

Why:      a client that relies on step scaling to keep adding capacity while a breach persists gets one step and then a flat line — capacity never reaches the level the policy's StepAdjustments and MaxCapacity describe, so autoscaling under sustained load is silently a no-op after the first action. Cooldown tests then pass for the wrong reason (nothing moves, so nothing moves early), and runbooks reading DescribeScalingActivities see no record of the actions AWS would have taken.

Fix:      the application-autoscaling step-scaling component — the alarm-to-policy invocation path and the Cooldown gate in the scaling-activity scheduler. A policy must stay subscribed to its alarm's ALARM state and apply its step adjustment on the first invocation after Cooldown elapses (clamped to MaxCapacity), recording the activity with its "Setting desired count to <n>." description and a Cause naming the alarm and the policy, instead of acting once per alarm transition. Note the opposite-direction causes already filed, so the fix must gate on the cooldown rather than removing the transition rule wholesale: closed issue 20261129T011524Z-application-autoscaling-ecs-a-step-scaling-policy-re.md (a step policy re-firing WITHIN its cooldown with no new transition) and open 20261119T124426Z-application-autoscaling-cloudwatch-ec2-e-application-autoscaling-cloudwatch-ec2-ecs-sqs-a-step.md. The correct rule is one re-invocation per minute while the alarm sits in ALARM, suppressed until (previous activity EndTime + Cooldown) and applied on the first invocation after it.

Traces:   application-autoscaling__cloudwatch__ec2__ecs__elbv2.step-scaling-continuing-alarm-adds-nothing-until-the-cooldown-ends. Open application-autoscaling issues that do NOT carry this check's replay key and are different causes: 20261125T215426Z (the first activity not recorded at all), 20261127T045830Z (an activity marked Successful before ECS fulfils it) and 20261127T153044Z (tag operations on a missing scalable target).

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1181/1317 passed (89.7%), bootstrap_signal false. Service heading `### application-autoscaling__cloudwatch__ec2__ecs__elbv2`: 1/2 (50%), 1 failed, with no OWNED / ALREADY FILED marker.

[mismatch] application-autoscaling__cloudwatch__ec2__ecs__elbv2.step-scaling-continuing-alarm-adds-nothing-until-the-cooldown-ends
  File "check_application_autoscaling__cloudwatch__ec2__ecs__elbv2_step_scaling_continuing_alarm_adds_nothing_until_the_cooldown_ends.py", line 368, in run
    final = _poll_until(probe, lambda d: d > first_desired, timeout_s=_SECOND_ACTION_S, interval_s=4.0, ...)
  File "...", line 46, in _poll_until
    raise AssertionError(f'{description} not observed within {timeout_s}s; last saw {last!r}')
  AssertionError: the continuing alarm adding the next step after the 120s cooldown (alarm ALARM) not observed within 270.0s; last saw 2

Expected (AWS): with a Fargate ECS service registered as a scalable target (ServiceNamespace='ecs', ScalableDimension='ecs:service:DesiredCount', MinCapacity=1, MaxCapacity=3) and a StepScaling policy (AdjustmentType='ChangeInCapacity', MetricAggregationType='Maximum', Cooldown=120, StepAdjustments=[{MetricIntervalLowerBound: 0.0, ScalingAdjustment: 1}]) wired as the AlarmActions of a 10 s high-resolution alarm, the first step takes desiredCount 1 -> 2; while the 120 s Cooldown runs the still-breaching alarm adds nothing; after the Cooldown has elapsed from the first activity's EndTime the SAME alarm (still in ALARM, never transitioning out) drives the policy again and desiredCount advances to 3, with a second activity whose Description is 'Setting desired count to 3.', whose StartTime >= first activity EndTime + 120 s, and whose Cause names the alarm and the policy.
Actual (emulator): desiredCount remains 2 for the whole 270 s window (Cooldown 120 s plus 150 s for the alarm's re-invocation and the activity) and DescribeScalingActivities records no second activity. The capacities 1/2/3, the 120 s cooldown and the 270 s ceiling are this run's configuration and the ceiling is never asserted as a latency; the defect is that capacity never changes again after the first step while the alarm stays in ALARM.

Controls that PASSED first in the same check: DescribeScalingPolicies echoes Cooldown=120 for the stored policy; DescribeAlarms shows the alarm's AlarmActions is exactly the policy ARN and its Period is 10; the alarm reached ALARM on the published breach; the first activity 'Setting desired count to 2.' reached an EndTime.

Smithy consulted: StepScalingPolicyConfiguration{AdjustmentType, StepAdjustments, MetricAggregationType, Cooldown} with Cooldown — "The amount of time, in seconds, to wait for a previous scaling activity to take effect. If not specified, the default value is 300"; no alarm-invocation rule is modelled.

## Steps to Reproduce
1. git_clone the repo, boot the emulator built from the checkout and replay simparity-behavioral-aws-v1; the check in trace_ids reproduces under `### application-autoscaling__cloudwatch__ec2__ecs__elbv2`.
2. Create a Fargate ECS cluster, task definition and service with desiredCount=1 and wait until DescribeServices reports desiredCount 1.
3. RegisterScalableTarget(ServiceNamespace='ecs', ResourceId='service/<cluster>/<service>', ScalableDimension='ecs:service:DesiredCount', MinCapacity=1, MaxCapacity=3).
4. PutScalingPolicy(PolicyType='StepScaling', StepScalingPolicyConfiguration={AdjustmentType:'ChangeInCapacity', MetricAggregationType:'Maximum', Cooldown:120, StepAdjustments:[{MetricIntervalLowerBound:0.0, ScalingAdjustment:1}]}) and confirm DescribeScalingPolicies echoes Cooldown=120.
5. PutMetricAlarm on a high-resolution custom metric (Period=10, EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=50.0, ComparisonOperator='GreaterThanThreshold', TreatMissingData='notBreaching') with AlarmActions=[the policy ARN].
6. Publish 75.0 on that metric every few seconds from now on, so the alarm reaches ALARM and never leaves it.
7. Observe desiredCount move 1 -> 2 and poll DescribeScalingActivities until the activity 'Setting desired count to 2.' has an EndTime.
8. Keep publishing 75.0 and keep reading desiredCount for Cooldown + 150 s. Expected: desiredCount advances to 3 at or after (first activity EndTime + 120 s), with a second activity 'Setting desired count to 3.' whose StartTime is at or after that instant and whose Cause names the alarm and the policy; DescribeAlarmHistory shows no transition out of ALARM. Observed: desiredCount stays at 2 for the whole window and no second activity exists.
9. Re-replay the check id in trace_ids to confirm the fix.
