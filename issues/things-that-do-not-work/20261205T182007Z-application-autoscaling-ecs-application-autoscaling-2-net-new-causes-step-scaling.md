Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling__ecs.step-scaling-cooldown-nets-the-prior-step-then-adds-the-whole-step-after-it application-autoscaling__ecs.step-scaling-exact-bound-picks-the-step-farther-from-the-threshold-on-both-sides application-autoscaling__ecs.step-scaling-scale-in-cooldown-suppresses-then-permits
Issue-Key: application-autoscaling__ecs.step-scaling-cooldown-nets-the-prior-step-then-adds-the-whole-step-after-it|run#22|AssertionError|assert first_activity['Description'] == f'Setting desired count to {expected_first}.', (
Issue-Key: application-autoscaling__ecs.step-scaling-exact-bound-picks-the-step-farther-from-the-threshold-on-both-sides|run#12|AssertionError|assert scaled and {a['Description'] for a in scaled} == {
Issue-Key: application-autoscaling__ecs.step-scaling-scale-in-cooldown-suppresses-then-permits|run#37|AssertionError|assert cooldown_from > first[0]['StartTime'], (
Issue-Commit: 2c055b736f3dd268d4939bc0b531b3d16a047dd6

# application-autoscaling: 2 net-new causes — step scaling records an extra 'Attempting to scale due to alarm triggered' activity beside the real one, and an activity's EndTime equals its StartTime

> _Note: this issue was identified against the code base at commit `2c055b736f3dd268d4939bc0b531b3d16a047dd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeScalingActivities

## Description
Two net-new root causes in the Application Auto Scaling scaling-activity log that step-scaling policies write and `DescribeScalingActivities` reports. In all three failing checks the capacity movement itself is CORRECT — ECS `desiredCount` lands on exactly the value the selected step adjustment implies — so this is purely a defect in the activity records the service publishes for that movement, and in the timestamps clients derive cooldown windows from.

Cause 1 of 2: a step-scaling capacity movement publishes a SECOND, differently-worded scaling activity alongside the real one.
  AWS:      Smithy: `DescribeScalingActivities` -> `ScalingActivities` is a list of `ScalingActivity`; `ScalingActivity.Description` is documented as "A simple description of what action the scaling activity intends to accomplish" and `ScalingActivity.Cause` as "A simple description of what caused the scaling activity to happen" — the alarm attribution belongs in `Cause`, not in `Description`. Recorded behavior: for one step-scaling capacity movement to N tasks, Application Auto Scaling records exactly ONE scaled activity (one that carries no `NotScaledReasons`), and its `Description` is `Setting desired count to <N>.` — fixed text `Setting desired count to ` + `.` with the single variable part <N>, the new desired count taken from the step adjustment applied to the target's current capacity. No activity whose `Description` is `Attempting to scale due to alarm triggered` is recorded; that string is not AWS's `Description` text for any Application Auto Scaling activity.
  Emulator: for a single movement it reports TWO scaled activities. On `ecs:service:DesiredCount` scaling to 9 the activity set is `['Setting desired count to 9.', 'Attempting to scale due to alarm triggered']` where AWS reports only `Setting desired count to 9.`. Worse, the spurious record also carries an `EndTime` and sorts as the newest/first-fulfilled activity, so a client that reads the first activity with an `EndTime` (the normal way to find the instant a movement completed) gets `Description == 'Attempting to scale due to alarm triggered'` instead of `Setting desired count to 2+<initial>.`
  Why:      a client cannot count scaling events or identify what a target did. Each step-scaling breach appears to have produced two activities, so event counts double; and the record that looks newest/fulfilled is the fabricated one, so a client reading the activity log to learn the new desired count or to key off the completed movement reads a sentence with no capacity value in it at all. Anything auditing or alarming on the activity log (cooldown derivation, scaling-event dashboards, change records) is wrong by one record per breach.
  Fix:      the step-scaling execution path that records activities into this service's state — `ComAmazonawsApplicationautoscalingAnyscalefrontendserviceState::record_capacity_change` and whatever alarm-driven caller also appends an activity for the same movement; one capacity movement must append exactly one scaled activity, and the alarm attribution text belongs in that activity's `Cause`, never as a second record or as its `Description`. The `DescribeScalingActivities` handler itself is reporting-only and is not the source.
  Traces:   failing checks `application-autoscaling__ecs.step-scaling-exact-bound-picks-the-step-farther-from-the-threshold-on-both-sides` (asserts the scaled-activity Description set equals exactly {`Setting desired count to 9.`}) and `application-autoscaling__ecs.step-scaling-cooldown-nets-the-prior-step-then-adds-the-whole-step-after-it` (reads the first activity carrying an `EndTime` and finds the spurious record). Component: services/service-com-amazonaws-applicationautoscaling-anyscalefrontendservice/src/state.rs (`record_capacity_change`), reported by services/service-com-amazonaws-applicationautoscaling-anyscalefrontendservice/src/ops/describe_scaling_activities.rs.

Cause 2 of 2: a fulfilled scaling activity reports `EndTime` equal to its `StartTime`.
  AWS:      Smithy: `ScalingActivity.StartTime` — "The Unix timestamp for when the scaling activity began"; `ScalingActivity.EndTime` — "The Unix timestamp for when the scaling activity ended". A `Successful` activity began and then ended, so its `EndTime` is strictly after its `StartTime`, and the step-scaling cooldown window documented in step-scaling-policy-overview.html runs from that `EndTime` plus the policy's `Cooldown`.
  Emulator: a `Successful` scale-in activity reports an `EndTime` byte-identical to its `StartTime` (both the same instant, to the microsecond), i.e. a zero-duration activity.
  Why:      the cooldown window a client computes is anchored to the wrong instant. Deriving `EndTime + Cooldown` from an `EndTime` that is really the start instant shortens the window by the whole fulfilment duration, so a client believes a scale-in cooldown has expired while Application Auto Scaling still considers it open (and vice versa for a client that waits on the window). It also makes every activity look instantaneous, so fulfilment latency is unobservable.
  Fix:      the state transition that fulfils a recorded activity — stamp `EndTime` at the instant the capacity movement is actually reconciled (the fulfilment instant the activity's terminal status is already derived from in `describe_scaling_activities.rs`), not at the instant the activity was created. `EndTime` must remain absent while the activity is still in flight and be strictly greater than `StartTime` once set.
  Traces:   failing check `application-autoscaling__ecs.step-scaling-scale-in-cooldown-suppresses-then-permits`. Component: services/service-com-amazonaws-applicationautoscaling-anyscalefrontendservice/src/state.rs (`record_capacity_change` and the fulfilment stamp it writes).

## Evidence
Cause 1 — check `step-scaling-exact-bound-picks-the-step-farther-from-the-threshold-on-both-sides`:
  Expected (AWS): scaled activities for the target == {'Setting desired count to 9.'}
  Actual (emulator): ['Setting desired count to 9.', 'Attempting to scale due to alarm triggered']
  AssertionError: out-on-bound: the target reports scaling activities ['Setting desired count to 9.', 'Attempting to scale due to alarm triggered'], expected only "Setting desired count to 9."

Cause 1 — check `step-scaling-cooldown-nets-the-prior-step-then-adds-the-whole-step-after-it`:
  Expected (AWS): the first activity carrying an EndTime has Description 'Setting desired count to <initial+2>.'
  Actual (emulator): Description 'Attempting to scale due to alarm triggered'
  AssertionError: leg 1: the activity described itself as 'Attempting to scale due to alarm triggered'
  (desiredCount itself was correct in this leg — only the activity record diverged.)

Cause 2 — check `step-scaling-scale-in-cooldown-suppresses-then-permits`:
  Expected (AWS): activity.EndTime > activity.StartTime for the single Successful scale-in activity
  Actual (emulator): EndTime == StartTime (same instant to the microsecond)
  AssertionError: leg 1: the activity reports EndTime <ts>, not after its StartTime <ts>; the cooldown window is derived from that EndTime
  (the literal timestamp in that message is a per-run clock value and is not part of the requirement; the requirement is the strict ordering.)

Note on severity: in every one of the three checks the ECS desiredCount produced by the step adjustment was correct, so the divergence is confined to the published ScalingActivity records (extra record, wrong Description, non-advancing EndTime).

## Steps to Reproduce
1. RegisterScalableTarget for ServiceNamespace=ecs, ScalableDimension=ecs:service:DesiredCount on an ECS service (ResourceId service/<cluster>/<service>), MinCapacity below and MaxCapacity above the counts used.
2. PutScalingPolicy with PolicyType=StepScaling and a StepScalingPolicyConfiguration using AdjustmentType=ChangeInCapacity, a non-zero Cooldown, and step intervals bounded at a non-zero MetricIntervalUpperBound.
3. PutMetricAlarm on a custom metric and drive it into ALARM so the policy fires once.
4. Poll ECS DescribeServices until desiredCount moves — it moves to the correct value.
5. Call DescribeScalingActivities for that ResourceId/ScalableDimension.
   Cause 1: two scaled activities (no NotScaledReasons) are returned for the one movement — 'Setting desired count to <N>.' plus 'Attempting to scale due to alarm triggered'; the latter also carries an EndTime and sorts newest. AWS returns only the first.
   Cause 2: the Successful activity's EndTime equals its StartTime; AWS reports EndTime strictly after StartTime, and the step-scaling cooldown window is EndTime + Cooldown.
