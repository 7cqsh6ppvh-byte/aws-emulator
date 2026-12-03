Issue-Source: trace-sweep-divergence
Issue-Trace: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals
Issue-Step: teardown#24
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: ec2|DeleteSubnet|2xx->4xx|status
Issue-Key: ec2|DeleteVpc|2xx->4xx|status
Issue-Commit: 1075fccbc0c5fbd818ad582aeeea68aef74411a0

# ec2 teardown of an emptied subnet and VPC is refused with 400 DependencyViolation after the occupant instance is gone

> _Note: this issue was identified against the code base at commit `1075fccbc0c5fbd818ad582aeeea68aef74411a0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteSubnet

## Description
2 net-new causes sharing one fault: the EC2 VPC-teardown path keeps a stale occupancy reference for an instance that is no longer running, so both DeleteSubnet and DeleteVpc answer a 400 DependencyViolation for resources AWS deletes with 200. Both causes are reported by the replay with EMPTY owned_by (no open issue carries their replay keys). The closest prior report, 20261103T123451Z-ec2-refuses-valid-requests-with-400-or-501.md (its causes 4 and 5, 'DeleteSubnet/DeleteVpc dependency bookkeeping in state - stale references survive the dependents' deletion'), is RESOLVED, so it does not cover these steps; the same fault is reachable again on the Auto Scaling teardown path.

Cause 1 of 2: DeleteSubnet refuses an emptied subnet.
AWS: Smithy com.amazonaws.ec2#DeleteSubnet takes SubnetId (required) + DryRun and returns Unit - it declares NO error shapes (EC2 models none), so error semantics are recorded behavior only. Its own documentation states the rule: 'Deletes the specified subnet. You must terminate all running instances in the subnet before you can delete the subnet.' A subnet whose instances are terminated (or shutting-down) and whose network interfaces have been released therefore has no dependency, and the recorded response for this teardown step is HTTP 200 with the empty DeleteSubnetResponse (the request id in it is a per-run value, not a requirement). AWS only refuses while something still holds a place in the subnet, and then with HTTP 400, Code 'DependencyViolation', Message "The subnet '<subnet-id>' has dependencies and cannot be deleted." - fixed text apart from the subnet id, which is taken from the request.
Emulator: the same step answers HTTP 400. The replay captured only the status ('status: expected 200, got 400'); for a subnet the store still holds, the single 400 this handler can emit is that DependencyViolation - services/service-com-amazonaws-ec2-amazonec2/src/ops/delete_subnet.rs lines 173-182 refuse whenever state::subnet_dependencies() is non-empty, after materialize_due_transitions(). So the store still reports an occupant for a subnet AWS considers empty, and the subnet is never removed.
Why: a client cannot complete teardown. Every create/use/delete cycle leaks a subnet, the account never returns to a clean state, and a retry loop gets a refusal that names no remediable dependency (the message deliberately names only the subnet), so the client has nothing to terminate and never makes progress. The refusal is also indistinguishable from a genuine in-use refusal, so an idempotent cleanup script cannot tell 'still busy' from 'emulator will never let go'.
Fix: the subnet dependency bookkeeping in the ec2 service state that DeleteSubnet reads - an instance that has reached terminated/shutting-down, and the network interface released with it, must stop counting as a subnet dependency (and the instance-termination path must release that occupancy when it settles), so the handler's gate sees an empty dependency set.
Hypothesis (stated by neither the model nor the recording): the occupancy is left behind because this fixture's earlier TerminateInstanceInAutoScalingGroup is itself refused (open issue 20261201T122531Z-autoscaling-terminateinstanceinautoscalinggroup-refuses-a-valid-single-instance-termination.md, same fixture, task#18), so the instance never terminates. Even on that reading the ec2 side is a defect to close: the dependency set must be taken against CURRENT instance state, and a subnet whose instances are gone must delete.
Traces: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#teardown#24.

Cause 2 of 2: DeleteVpc refuses an emptied VPC.
AWS: Smithy com.amazonaws.ec2#DeleteVpc takes VpcId (required) + DryRun and returns Unit, and likewise declares no error shapes - recorded behavior only. Its documentation states the rule: all gateways and resources associated with the VPC must be detached or deleted first (instances terminated, non-default security groups deleted); the delete itself removes the VPC's default security group, network ACL and route table, so those are never dependencies. Once its subnets are gone the recorded response is HTTP 200 with the empty DeleteVpcResponse. AWS refuses only while an association remains, with HTTP 400, Code 'DependencyViolation', Message "The vpc '<vpc-id>' has dependencies and cannot be deleted." - fixed text apart from the VPC id taken from the request.
Emulator: the same step answers HTTP 400 ('status: expected 200, got 400'). For a VPC the store still holds, the only 400 this handler can emit is that DependencyViolation - services/service-com-amazonaws-ec2-amazonec2/src/ops/delete_vpc.rs lines 176-184 refuse whenever state::vpc_dependencies() is non-empty. The VPC is never removed.
Why: the whole estate leaks, not just the subnet - VPC ids, their default groups, ACLs and route tables accumulate for the life of the emulator, and a test that reruns the same scenario eventually exhausts the per-store record ceiling. A client doing ordered teardown (instances, then subnets, then VPC) is stopped at the last step with a refusal naming nothing it can act on.
Fix: the VPC dependency bookkeeping in the ec2 service state that DeleteVpc reads. It must not count a subnet the store no longer holds, nor a terminated instance or a released interface; with Cause 1 fixed the subnet is removed and this gate must then see an empty set. Both gates should derive dependencies from the live resource maps rather than from a reference count maintained alongside them.
Traces: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#teardown#25.

## Evidence
Fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals, service ec2, verdict mismatch on two steps; neither carries a stub_path and both report owned_by: [] (no open issue holds their replay keys).

Cause 1 - step teardown#24, operation DeleteSubnet.
  divergence_key: service=ec2|DeleteSubnet|status=200->400|keys=status
  Expected (AWS, from the recording): HTTP 200, empty DeleteSubnetResponse envelope.
  Actual (emulator): HTTP 400. Replay detail: 'status: expected 200, got 400'. The replay did not capture the error envelope, so its Code/Message are not quoted from the wire; the only client refusal delete_subnet.rs can emit for a subnet the store holds is state::dependency_violation("The subnet '<subnet-id>' has dependencies and cannot be deleted.") (src/ops/delete_subnet.rs:178-181) - HTTP 400, Code DependencyViolation. In that message only the subnet id varies (it is echoed from the request); the rest is fixed text.

Cause 2 - step teardown#25, operation DeleteVpc.
  divergence_key: service=ec2|DeleteVpc|status=200->400|keys=status
  Expected (AWS, from the recording): HTTP 200, empty DeleteVpcResponse envelope.
  Actual (emulator): HTTP 400. Replay detail: 'status: expected 200, got 400'. Same reasoning: the only refusal delete_vpc.rs can emit for a stored VPC is state::dependency_violation("The vpc '<vpc-id>' has dependencies and cannot be deleted.") (src/ops/delete_vpc.rs:180-183) - HTTP 400, Code DependencyViolation, with only the VPC id varying.

Context (not re-filed here): the same fixture's task#18 TerminateInstanceInAutoScalingGroup diverges too and IS owned, by 20261201T122531Z-autoscaling-terminateinstanceinautoscalinggroup-refuses-a-valid-single-instance-termination.md. That issue's prose calls these two teardown steps a cascade covered by 20261103T123451Z-ec2-refuses-valid-requests-with-400-or-501.md - but that issue is RESOLVED (status fixed) and the replay reports these steps as unowned, so they are filed here as net-new ec2 causes. The requirement is independent of the cascade: a subnet/VPC with no live occupant must delete with 200.

## Steps to Reproduce
1. CreateVpc, then CreateSubnet inside it, and a launch template referencing an Amazon Linux AMI and a t3.micro instance type.
2. CreateAutoScalingGroup against that launch template with VPCZoneIdentifier naming the subnet and DesiredCapacity=1; wait until one instance is in service in the subnet.
3. Remove the instance (TerminateInstanceInAutoScalingGroup, or TerminateInstances directly) and poll DescribeInstances until it reports no running instance in the subnet and no attached network interface remains.
4. Call DeleteSubnet(SubnetId=<that subnet>): AWS answers HTTP 200 with an empty DeleteSubnetResponse. The emulator answers HTTP 400 (DependencyViolation, "The subnet '<subnet-id>' has dependencies and cannot be deleted.").
5. Call DeleteVpc(VpcId=<that VPC>): AWS answers HTTP 200 with an empty DeleteVpcResponse. The emulator answers HTTP 400 (DependencyViolation, "The vpc '<vpc-id>' has dependencies and cannot be deleted.").
6. Re-replay fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals, steps teardown#24 (DeleteSubnet) and teardown#25 (DeleteVpc), to confirm both now answer 200.
