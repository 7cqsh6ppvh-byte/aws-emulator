Issue-Source: trace-sweep-divergence
Issue-Trace: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals
Issue-Step: task#18
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling|TerminateInstanceInAutoScalingGroup|2xx->4xx|$.TerminateInstanceInAutoScalingGroupResponse
Issue-Key: autoscaling|TerminateInstanceInAutoScalingGroup|2xx->4xx|status
Issue-Commit: bd7d47ea997fc542b8c1aa36c62b1b1b24a4b0b4

# autoscaling TerminateInstanceInAutoScalingGroup refuses a valid single-instance termination with HTTP 400 instead of recording an InProgress scaling activity

> _Note: this issue was identified against the code base at commit `bd7d47ea997fc542b8c1aa36c62b1b1b24a4b0b4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TerminateInstanceInAutoScalingGroup

## Description
1 net-new root cause on the Auto Scaling manual instance-removal path.

Cause 1 of 1: in the recorded trajectory that first exercises the removal REFUSALS (a decrement that would breach the group's MinSize, and the in-use refusals around it) and then performs the removal that is actually allowed, the final, allowed TerminateInstanceInAutoScalingGroup call is refused by the emulator with HTTP 400 and no response body, where AWS accepts it with HTTP 200.

AWS: Smithy com.amazonaws.autoscaling#TerminateInstanceInAutoScalingGroup takes InstanceId (XmlStringMaxLen19) or InstanceIds (TerminationInstanceIds, 1..100, which also requires AutoScalingGroupName) plus the required boolean ShouldDecrementDesiredCapacity, and returns ActivityType. Its ONLY modeled errors are ScalingActivityInProgressFault (awsQueryError ScalingActivityInProgress, HTTP 400) and ResourceContentionFault (ResourceContention, HTTP 500); a precondition refusal is otherwise the awsQuery common error ValidationError at HTTP 400. For a request that is allowed — a request naming a single instance the group holds, where either ShouldDecrementDesiredCapacity=false or the decrement leaves the desired capacity at or above the group's current MinSize — the operation 'simply makes a termination request' and answers HTTP 200 with a single Activity (the InstanceId form populates Activity, the InstanceIds form populates Activities): StatusCode 'InProgress', Progress '0', Description 'Terminating EC2 instance: <instance-id>' (fixed text plus the id from the request), Details a JSON object naming the placement of that instance ('Subnet ID' and 'Availability Zone' keys, values from the instance's own placement), an empty Cause for a direct user-requested termination, AutoScalingGroupName/AutoScalingGroupARN of the group and a StartTime; the instance then moves to Terminating and leaves the group. Recorded behavior for this step: HTTP 200 with exactly that TerminateInstanceInAutoScalingGroupResponse/TerminateInstanceInAutoScalingGroupResult/Activity envelope (ActivityId, StartTime and the generated instance id are per-run values, not requirements).

Emulator: the same step answers HTTP 400 with no TerminateInstanceInAutoScalingGroupResponse at all — the replay reports 'status: expected 200, got 400' and '$.TerminateInstanceInAutoScalingGroupResponse: missing'. No activity is recorded and the instance is never taken out of service, so the allowed removal is unreachable: whatever earlier refusal the trajectory established, the emulator keeps refusing after the condition that justified the refusal has been lifted.

Hypothesis (stated by neither the model nor the recording): one of the client-side gates in the handler fires on a request AWS admits. services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/ops/terminate_instance_in_auto_scaling_group.rs is the only place this path can answer 400: the no-instance / group-name-required gates (lines 194-209), the absent-group and instance_not_in_group gates (lines 242-262), and the MinSize gate at lines 268-280, which refuses when group.desired_capacity - count < group.min_size with crate::state::min_size_breach_message (state.rs:4478). The most likely reading is that the group's stored MinSize/DesiredCapacity do not reflect the preceding write that made this removal legal (a group update's MinSize/desired merge is already reported diverging by open issue 20261022T112459Z-autoscaling-group-round-trip-create-skips-min-max.md and by the fixture autoscaling-update-group-partial-merges-and-clamps-desired-capacity), so the MinSize gate still fires; the alternative is that the named instance is no longer matched by StoredGroup::instances_to_terminate (state.rs:1631) after the earlier probes, which would instead produce the instance-not-in-group refusal. Either way the emulator must admit the request and record the InProgress activity. No open issue carries this step's replay key: 20261127T134250Z-autoscaling-write-path-validation-gaps-let-invalid-mixed.md and 20261128T214326Z-autoscaling-group-write-path-launch-source-and-launch.md cover over-permissive CREATE/UPDATE/PutScalingPolicy/PutWarmPool validation (the opposite direction), and 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md covers SetDesiredCapacity bound refusals that never reach a verdict.

Why: a client that manages group membership by hand — lower MinSize, then remove the instance — gets a hard 400 for a call AWS performs, so the instance is never taken out of service and the group never shrinks. The refusal is indistinguishable from the legitimate min-size refusal the same client just handled, so a retry loop that lowers MinSize and retries never makes progress. It also poisons everything downstream of the removal in the same session: the surviving instance keeps its ENI/placement, so the later DescribeScalingActivities page and the subnet/VPC teardown in this fixture diverge too (those cascade steps are reported under open issues 20261130T091418Z-autoscaling-scaling-activity-reporting-diverges-cancelled-launch-description.md and 20261103T123451Z-ec2-refuses-valid-requests-with-400-or-501.md and are not re-filed here).

Fix: the precondition validation in the TerminateInstanceInAutoScalingGroup handler and the group state it reads — the MinSize/DesiredCapacity gate and the membership lookup must be taken against the group's CURRENT stored bounds and instance set, so a request that the group's present configuration allows is admitted and records its activity instead of being refused.

Traces: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#18.

## Evidence
Fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals, step task#18, operation TerminateInstanceInAutoScalingGroup (service autoscaling).

Expected (AWS, from the recording): HTTP 200 with
  TerminateInstanceInAutoScalingGroupResponse.TerminateInstanceInAutoScalingGroupResult.Activity =
    { AutoScalingGroupName: <group>, AutoScalingGroupARN: <group arn>,
      Description: 'Terminating EC2 instance: <instance-id>',
      Cause: '', Progress: '0', StatusCode: 'InProgress',
      Details: '{"Subnet ID":"<subnet of the instance>","Availability Zone":"<zone of the instance>"}',
      ActivityId: <generated>, StartTime: <generated> }
  plus ResponseMetadata.RequestId.
The fixed requirements are the 200 status, the Activity member (not Activities, because the request names one instance through InstanceId), StatusCode 'InProgress', Progress '0', the empty Cause, and the Description/Details templates; the activity id, start time, group name, subnet, zone and instance id are values from the request and the emulator's own state, not literals of this recording.

Actual (emulator): HTTP 400 — 'status: expected 200, got 400' and '$.TerminateInstanceInAutoScalingGroupResponse: missing (expected {...Activity...}, got None)'. The 400 carries no TerminateInstanceInAutoScalingGroupResult, so no scaling activity is recorded and the instance is not taken out of service. The replay did not capture the error envelope the 400 carried, so its Code/Message are not quoted here; the only client refusals this handler can emit are the awsQuery ValidationError messages in src/ops/terminate_instance_in_auto_scaling_group.rs (no-instance, group-name-required-with-InstanceIds, absent-group, instance-not-in-group, and the min-size breach message 'Currently, desiredSize equals minSize (<minSize>). Terminating instance without replacement will violate group's min size constraint. Either set shouldDecrementDesiredCapacity flag to false or lower group's min size.'), none of which applies to a removal AWS performs.

Cascade in the same fixture (already owned, listed for context only): task#19 DescribeScalingActivities and teardown#24/#25 DeleteSubnet/DeleteVpc also diverge because the instance was never terminated.

## Steps to Reproduce
1. Create a VPC and subnet and a launch template (Amazon Linux 2023 AMI, t3.micro).
2. CreateAutoScalingGroup against that launch template with MinSize=1, MaxSize>=1, DesiredCapacity=1 and VPCZoneIdentifier naming the subnet; wait until the group reports one instance.
3. Call TerminateInstanceInAutoScalingGroup(InstanceId=<that instance>, ShouldDecrementDesiredCapacity=true) while desiredSize equals minSize: expect HTTP 400 ValidationError with the min-size-constraint message (this part matches today).
4. Lift the condition the refusal named — UpdateAutoScalingGroup(MinSize=0) (or re-issue the call with ShouldDecrementDesiredCapacity=false) — and re-read the group to confirm the new bounds.
5. Call TerminateInstanceInAutoScalingGroup again for the same instance: expect HTTP 200 with a single Activity (StatusCode 'InProgress', Progress '0', Description 'Terminating EC2 instance: <instance-id>', empty Cause, Details naming the instance's Subnet ID and Availability Zone), and the instance moving to Terminating and leaving the group. The emulator answers HTTP 400 with no response body.
6. Re-replay fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals, step task#18, to confirm the fix.
