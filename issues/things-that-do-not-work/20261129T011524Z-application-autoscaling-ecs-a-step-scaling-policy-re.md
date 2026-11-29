Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch
Issue-Key: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch|run#30|AssertionError|assert subject_now == after_out['subject'], (
Issue-Commit: a683f8311719090b58baa5d52d8795a15e8ca76e

# application-autoscaling__ecs: a step-scaling policy re-fires while its CloudWatch alarm stays in ALARM, applying its ChangeInCapacity a second time with no new alarm transition

> _Note: this issue was identified against the code base at commit `a683f8311719090b58baa5d52d8795a15e8ca76e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutScalingPolicy

## Description
One root cause, grounded in 1 failing check the suite report lists under `### application-autoscaling__ecs`, marked neither "ALREADY FILED" nor "OWNED by" an open issue. The same check id appears in the open issue 20261128T010719Z-application-autoscaling-ecs-2-net-new-causes-a-08754a.md, but that issue's replay key for it is pinned to the leg-4a assertion (`assert held == after_out['subject']`, the resume replay); the failure filed here is an EARLIER leg of the same check (`assert subject_now == after_out['subject']`, leg 2) and is a distinct cause, so that issue does not cover it.

Cause 1 of 1: a step-scaling policy invocation is repeated while its CloudWatch alarm remains continuously in ALARM, so capacity moves again by the policy's ChangeInCapacity without any OK->ALARM transition having occurred.

  AWS: Smithy (com.amazonaws.applicationautoscaling#AnyScaleFrontendService) models StepScalingPolicyConfiguration{AdjustmentType, StepAdjustments, Cooldown, MetricAggregationType}, with Cooldown documented as "The amount of time, in seconds, to wait for a previous scaling activity to take effect. If not specified, the default value is 300", and SuspendedState{DynamicScalingInSuspended, DynamicScalingOutSuspended, ScheduledScalingSuspended} where ScheduledScalingSuspended is "Whether scheduled scaling is suspended". A step policy is invoked by its CloudWatch alarm ACTION, and CloudWatch invokes alarm actions only when the alarm's state CHANGES. Consequently, on AWS a single OK->ALARM transition on a scale-out alarm produces exactly ONE scaling activity and one capacity change of the policy's ChangeInCapacity; while the alarm then sits in ALARM, no further activity is produced, and the expiry of the policy's Cooldown is not itself a trigger. A scalable target whose capacity already lies strictly inside a scheduled action's MinCapacity/MaxCapacity, and whose ScheduledScalingSuspended is true, must therefore hold its capacity unchanged across the scheduled minute.

  Emulator: the subject target's ECS desiredCount moved from the post-scale-out value to that value plus the scale-out policy's ChangeInCapacity again (11 -> 14 with ScalingAdjustment +3 in the replay) across the scheduled minute, with no fresh alarm transition in that window: the scale-out alarm had been driven to ALARM once in leg 1 and was held there. The leg's bounds assertions passed first (the subject's Min/MaxCapacity were still the registered (1, 40) and only the unsuspended twin's bounds were rewritten), so the scheduled action was correctly withheld and the extra movement is a SECOND dynamic scale-out fire, not the scheduled action. The signature is a policy evaluated periodically against the alarm's current STATE (and re-fired once Cooldown elapses) instead of once per alarm state transition.

  Why: a client sees capacity ratchet up without bound while a metric stays above its threshold — each cooldown expiry adds another ChangeInCapacity step. Nothing in DescribeScalingActivities or the alarm history explains the extra activities, autoscaling cost and capacity are multiples of what the policy specifies, and any test or runbook that counts activities per breach is wrong. It also makes suspension and scheduling behaviour unobservable, because capacity drifts under tests that depend on it being held.

  Fix: the scaling-decision path of the application-autoscaling crate — a step-scaling policy invocation must be driven by the alarm's state TRANSITION (one invocation per OK->ALARM edge, recorded as one scaling activity) and not by a periodic re-evaluation of the alarm's current state; Cooldown must only gate/withhold an invocation that a transition produced, and its expiry must never synthesize one.

  Traces: application-autoscaling__ecs.suspended-scaling-dimensions-are-independent-not-one-switch (leg 2).

## Evidence
Expected (AWS): with a scalable target (ServiceNamespace=ecs, ResourceId=service/<cluster>/<service>, ScalableDimension=ecs:service:DesiredCount, MinCapacity=1, MaxCapacity=40), a ChangeInCapacity scale-out step policy (ScalingAdjustment +3, Cooldown 90) wired as the action of one CloudWatch alarm and a scale-in step policy (-3) wired to another, a single OK->ALARM transition on the scale-out alarm raises ECS desiredCount by 3 exactly once. While that alarm remains in ALARM (no further transition), desiredCount stays at that value across the following minutes, including across the instant of a scheduled action that is withheld by ScheduledScalingSuspended=true.

Actual (emulator):

  File "check_application_autoscaling__ecs_suspended_scaling_dimensions_are_independent_not_one_switch.py", line 698, in run
    assert subject_now == after_out['subject']
  AssertionError: leg 2: the subject's desiredCount moved from 11 to 14 across the scheduled minute; a withheld scheduled action must move nothing

(11 and 14 are this run's capacities: 11 is the post-scale-out capacity from leg 1 (start 8 + ChangeInCapacity 3) and 14 is 11 plus the SAME +3 applied a second time. The requirement is one capacity change per alarm state transition, whatever the absolute counts. The subject's bounds were verified as the registered (1, 40) immediately before this read, and 11 is strictly inside the scheduled action's (2, 30), so neither the scheduled action nor a bound clamp can account for the move.)

## Steps to Reproduce
1. Create two ECS clusters each with a service, and register two identical scalable targets (a "subject" and a "twin"): `application-autoscaling register-scalable-target --service-namespace ecs --resource-id service/<cluster>/<service> --scalable-dimension ecs:service:DesiredCount --min-capacity 1 --max-capacity 40`, each service starting at desiredCount 8.
2. On each target, `put-scaling-policy` a step scale-OUT policy (AdjustmentType=ChangeInCapacity, ScalingAdjustment=+3, Cooldown=90) and a step scale-IN policy (ChangeInCapacity, -3, Cooldown=90), each wired as the AlarmActions of its own CloudWatch alarm over a custom metric.
3. `register-scalable-target --suspended-state DynamicScalingInSuspended=true,DynamicScalingOutSuspended=false,ScheduledScalingSuspended=true` on the subject only; `put-scheduled-action` on BOTH targets with ScalableTargetAction={MinCapacity:2,MaxCapacity:30} at an instant ~150s in the future.
4. Publish ONE breaching datapoint so each scale-out alarm transitions OK->ALARM, and let it stay in ALARM; wait for both services to report desiredCount 11.
5. Let the scheduled minute pass (the twin's bounds become (2,30); the subject's must stay (1,40)).
6. `ecs describe-services` on the subject: on AWS desiredCount is still 11; on the emulator it has advanced to 14 — the scale-out policy fired again with no new alarm transition.
