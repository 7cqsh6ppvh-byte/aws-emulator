Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-autoscaling.dynamic-scaling-out-suspended-withholds-then-resume-delivers
Issue-Shape-Id: com.amazonaws.applicationautoscaling#AnyScaleFrontendService
Issue-Key: application-autoscaling.dynamic-scaling-out-suspended-withholds-then-resume-delivers|_poll_until#40|AssertionError|raise AssertionError(f'{description} not observed within {timeout_s}s; last saw {last!r}')
Issue-Commit: 5f511ef989be10db71fb9db814638d3a1215c6af

# application-autoscaling: lifting DynamicScalingOutSuspended never re-evaluates a target-tracking policy whose alarm is still in ALARM — the withheld scale-out is dropped forever

> _Note: this issue was identified against the code base at commit `5f511ef989be10db71fb9db814638d3a1215c6af`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterScalableTarget

## Description
Cause 1 of 1: resuming dynamic scale-out does not re-evaluate target-tracking policies that are currently in breach, so the scale-out withheld during the suspension is never delivered.

Failing check ids: application-autoscaling.dynamic-scaling-out-suspended-withholds-then-resume-delivers

AWS: RegisterScalableTarget.SuspendedState.DynamicScalingOutSuspended is documented in the model as "Whether scale out by a target tracking scaling policy or a step scaling policy is suspended. Set the value to true if you don't want Application Auto Scaling to add capacity when a scaling policy is triggered. The default is false." (Smithy: SuspendedState.DynamicScalingOutSuspended, member of RegisterScalableTarget input; see also the suspend/resume page of the Application Auto Scaling user guide, which states that suspending dynamic scaling neither deletes the scaling policies nor their CloudWatch alarms). Suspension therefore only withholds the ACTION: the policy and its CloudWatch alarms keep running and keep evaluating. When the flag is set back to false while the policy's scale-out alarm is still in ALARM, real AWS resumes the policy on its normal evaluation cycle and applies the scale-out from the breach that is still in effect — no new metric movement is needed. The resumed action is recorded as a normal scaling activity in DescribeScalingActivities with StatusCode eventually 'Successful', Cause of the policy-driven form "monitor alarm <alarmName> in state ALARM triggered policy <policyName>" (fixed text: "monitor alarm ", " in state ALARM triggered policy "; variable parts: the TargetTracking-<resourceId>-<kind>-<uuid> alarm name of that policy's scale-out alarm and the PolicyName from PutScalingPolicy), and a Description of the form "Setting read capacity units to <newCapacity>." for the dynamodb:table:ReadCapacityUnits dimension (fixed text: "Setting read capacity units to "; variable part: the capacity the target was moved to), with the underlying DynamoDB table's ProvisionedThroughput.ReadCapacityUnits actually raised above MinCapacity.

Emulator: the withholding half is correct — while DynamicScalingOutSuspended=true the subject target records no scaling activities (including the IncludeNotScaledActivities view), its alarms are all still present, its scale-out alarm does reach ALARM, and the table stays at its starting read capacity, while an identically loaded unsuspended control target scales out. But after a second RegisterScalableTarget sets SuspendedState to {DynamicScalingInSuspended: false, DynamicScalingOutSuspended: false, ScheduledScalingSuspended: false} (the echo from DescribeScalableTargets is correct), DescribeScalingActivities for the subject target keeps returning an empty list: polled for 150s at 6s intervals, 'last saw []' — no activity at all, Successful or otherwise, and the table's read capacity never rises. The withheld scale-out is simply lost; nothing re-arms the policy from the alarm state that is still ALARM.

Why: a client that suspends scale-out during a maintenance window or a load test and then resumes it gets a target that stays permanently at its old capacity even though its tracked metric is still far above TargetValue. On AWS the capacity comes back within a couple of evaluation periods; on the emulator the resume is a no-op, so dashboards and tests that gate on 'capacity recovered after resume' hang, and automation that treats resume as sufficient to restore throughput silently under-provisions. The absence of any activity row also makes the lost action undiagnosable through DescribeScalingActivities.

Fix: the application-autoscaling scaling engine's suspended-state handling. Clearing a SuspendedState flag in the RegisterScalableTarget handler must re-arm the affected policies rather than only mutate the stored flag: on transition of DynamicScalingOutSuspended from true to false, the target's target-tracking (and step) policies must be re-evaluated against the CURRENT alarm state on the next evaluation tick, and a policy whose scale-out alarm is in ALARM must emit a scaling activity (policy-driven Cause naming that alarm and policy, Description naming the new capacity) and push the new capacity to the underlying resource. The evaluation loop must not require an alarm state TRANSITION to act, since the breach that occurred during the suspension will not repeat.

Traces: application-autoscaling.dynamic-scaling-out-suspended-withholds-then-resume-delivers (fails at the post-resume DescribeScalingActivities poll, 'the withheld scale-out ... being delivered after DynamicScalingOutSuspended was lifted, with the alarm still in ALARM not observed within 150.0s; last saw []').

## Evidence
Check: application-autoscaling.dynamic-scaling-out-suspended-withholds-then-resume-delivers [mismatch]

Setup (all passing): two provisioned DynamoDB tables under identical ConsistentRead load; subject registered on dynamodb / dynamodb:table:ReadCapacityUnits with MinCapacity=1, MaxCapacity=10 and SuspendedState={DynamicScalingInSuspended: false, DynamicScalingOutSuspended: true, ScheduledScalingSuspended: false}; control registered with no suspension. Both get an identical TargetTrackingScaling policy (TargetValue=40, PredefinedMetricType=DynamoDBReadCapacityUtilization, cooldowns 0).

Observed while suspended (matches AWS): control produced a Successful activity with Cause 'monitor alarm <TargetTracking-...-AlarmHigh-<uuid>> in state ALARM triggered policy <policy>' and its table's read capacity rose above 1; subject recorded zero activities, kept the same alarm kinds as the control, and its scale-out alarm reached StateValue 'ALARM', table still at 1 RCU.

After resume — the divergence:
  Expected: within a couple of evaluation periods, DescribeScalingActivities(ServiceNamespace='dynamodb', ResourceId='table/<subject>', ScalableDimension='dynamodb:table:ReadCapacityUnits') contains an activity with StatusCode='Successful', Cause='monitor alarm <subject scale-out alarm name> in state ALARM triggered policy <subject policy name>', Description='Setting read capacity units to <N>.' and the table's ProvisionedThroughput.ReadCapacityUnits = N > 1.
  Actual: AssertionError: the withheld scale-out for 'table/sim2real-behav-aas-so-susp-<id>' being delivered after DynamicScalingOutSuspended was lifted, with the alarm still in ALARM not observed within 150.0s; last saw []

The SuspendedState echo after the resuming RegisterScalableTarget was correct ({DynamicScalingInSuspended: false, DynamicScalingOutSuspended: false, ScheduledScalingSuspended: false}), so the flag is stored but never acted on. (Table/policy/alarm names and the exact capacity are per-run values; the requirement is the activity, its Cause/Description templates and the capacity increase, not these literals.)

## Steps to Reproduce
1. CreateTable two PROVISIONED DynamoDB tables with ReadCapacityUnits=1, WriteCapacityUnits=1 and wait for ACTIVE; put one item in each.
2. RegisterScalableTarget for table A (subject): ServiceNamespace='dynamodb', ResourceId='table/<A>', ScalableDimension='dynamodb:table:ReadCapacityUnits', MinCapacity=1, MaxCapacity=10, SuspendedState={DynamicScalingInSuspended:false, DynamicScalingOutSuspended:true, ScheduledScalingSuspended:false}.
3. RegisterScalableTarget for table B (control) with the same bounds and no SuspendedState.
4. PutScalingPolicy on both: PolicyType='TargetTrackingScaling', TargetTrackingScalingPolicyConfiguration={TargetValue:40, PredefinedMetricSpecification:{PredefinedMetricType:'DynamoDBReadCapacityUtilization'}, ScaleOutCooldown:0, ScaleInCooldown:0}.
5. Drive continuous ConsistentRead GetItem load against both tables until the control produces a Successful scaling activity and its table's ReadCapacityUnits exceeds 1 (the barrier).
6. Confirm the subject's scale-out alarm (DescribeAlarms with AlarmNamePrefix='TargetTracking-table/<A>-') is in StateValue 'ALARM' and that DescribeScalingActivities for the subject is empty and its table is still at 1 RCU — correct so far.
7. Keep the load running, then RegisterScalableTarget the subject again with SuspendedState={DynamicScalingInSuspended:false, DynamicScalingOutSuspended:false, ScheduledScalingSuspended:false}.
8. Poll DescribeScalingActivities for the subject. Expected: a 'Successful' activity whose Cause names the subject's scale-out alarm and policy and whose Description is 'Setting read capacity units to <N>.', plus DescribeTable showing ReadCapacityUnits > 1. Actual: the activity list stays empty indefinitely (150s observed) and the table stays at 1 RCU.
