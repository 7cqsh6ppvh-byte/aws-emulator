Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__events__iam.ecs-target-assign-public-ip-governs-the-eventbridge-launched-tasks-real-public-ip
Issue-Key: ecs__events__iam.ecs-target-assign-public-ip-governs-the-eventbridge-launched-tasks-real-public-ip|run#23|AssertionError|assert public_ip is not None and ipaddress.ip_address(public_ip).is_global, (
Issue-Commit: 0e9e8ea6ccba9ea41472e2e4f0463f30c7282838

# ECS awsvpc task ENI with AssignPublicIp ENABLED is given a loopback address (127.0.0.2) instead of a globally routable public IPv4

> _Note: this issue was identified against the code base at commit `0e9e8ea6ccba9ea41472e2e4f0463f30c7282838`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: the public IPv4 an emulated ECS/Fargate awsvpc task ENI is associated with is not a public address at all — it comes out of 127.0.0.0/8 (loopback), so any check or client that asserts the address class of a task's public IP fails.

AWS: when a Fargate task is launched with networkConfiguration.awsvpcConfiguration.AssignPublicIp = ENABLED, ECS provisions the task's elastic network interface and AWS associates an Amazon-provided *public* IPv4 address with it; EC2 then reports that address on the interface as NetworkInterfaces[].Association.PublicIp. Smithy (com-amazonaws-ec2-amazonec2): DescribeNetworkInterfaces -> NetworkInterface.Association is a NetworkInterfaceAssociation whose PublicIp member is documented as "The address of the Elastic IP address bound to the network interface" — i.e. a publicly routable IPv4 address from the Amazon public IPv4 pool, never an address from a reserved/non-global range. With AssignPublicIp = DISABLED there is no Association.PublicIp at all. The AWS model itself does not constrain the value beyond `String`, so the class of address is recorded behavior plus the documented task-networking contract (https://docs.aws.amazon.com/AmazonECS/latest/developerguide/task-networking-awsvpc.html); no status code or error code is involved — both calls succeed.

Emulator: the EventBridge-launched task with AssignPublicIp = ENABLED does get an ENI attachment that reaches ATTACHED and does carry an Association.PublicIp, but the value served by DescribeNetworkInterfaces for that interface is in the loopback range 127.0.0.0/8 (the replay observed 127.0.0.2 on the interface the emulator minted as eni-000000000000000e5 — the specific octet and the interface id are per-run values, the diverging part is the address range). ipaddress.ip_address(public_ip).is_global is therefore False.

Why: a client that asserts a Fargate task is publicly reachable, that registers the task's public IP somewhere (a DNS record, an allow-list, a health-check target), or that merely distinguishes "has a real public IP" from "has none" cannot tell the ENABLED case from a misconfiguration: 127.0.0.2 is a loopback address and is rejected by every is-global / is-public test, so AssignPublicIp = ENABLED reads as having produced no usable public address. It also makes AssignPublicIp indistinguishable in kind from the DISABLED twin for any consumer that validates the address rather than just its presence.

Fix: the public-IPv4 allocator used when an awsvpc task ENI is provisioned — the ECS RunTask / task-ENI provisioning path that requests a public address for AssignPublicIp = ENABLED, and the EC2 network-interface state that records Association (AllocationId/AssociationId/PublicIp/PublicDnsName) and serves it from DescribeNetworkInterfaces. It must draw from a globally routable IPv4 range (as AWS's public IPv4 pool is) rather than from loopback/reserved space, and must continue to leave Association absent when AssignPublicIp = DISABLED.

Traces: ecs__events__iam.ecs-target-assign-public-ip-governs-the-eventbridge-launched-tasks-real-public-ip.

Note on attribution: the suite lists this check under the heading `ecs__events__iam`, which is a multi-service heading rather than a single sdkId token, so the per-service bootstrap gate could not join it by exact equality; get_bootstrap_status() reports no pending services, and the emulator did answer every call in this check (CreateCluster, RegisterTaskDefinition, PutRule, PutTargets, PutEvents, DescribeTasks, DescribeNetworkInterfaces all succeeded), so it is filed as a fidelity finding against the ECS/EC2 task-networking path.

## Evidence
Failing assertion from the replay:

  File "check_ecs__events__iam_ecs_target_assign_public_ip_governs_the_eventbridge_launched_tasks_real_public_ip.py", line 72, in run
    assert public_ip is not None and ipaddress.ip_address(public_ip).is_global, (
  AssertionError: the EventBridge-launched target with AssignPublicIp ENABLED must get a real public IP on its ENI 'eni-000000000000000e5', got '127.0.0.2'

Expected (AWS): DescribeNetworkInterfaces on the ENI attached to the Fargate task launched from the target whose EcsParameters.NetworkConfiguration.awsvpcConfiguration.AssignPublicIp is ENABLED returns NetworkInterfaces[0].Association.PublicIp set to a globally routable IPv4 address from the Amazon public IPv4 pool (ipaddress.ip_address(ip).is_global is True), while the identical twin target with AssignPublicIp DISABLED returns no Association.PublicIp.

Actual (emulator): Association.PublicIp is an address in 127.0.0.0/8 — 127.0.0.2 in this run — which is loopback and not global. Both calls return HTTP 200; no error code or message is involved, so the divergence is purely the class of the address served.

## Steps to Reproduce
1. Create an ECS cluster and register a FARGATE task definition with networkMode=awsvpc (cpu 256 / memory 512, one container).
2. Create an EventBridge role trusting events.amazonaws.com with ecs:RunTask on * and iam:PassRole on the task role.
3. PutRule on the default bus with an EventPattern matching a unique source, then PutTargets with two ECS targets on the same cluster ARN and task definition: one with EcsParameters.NetworkConfiguration.awsvpcConfiguration.AssignPublicIp = "ENABLED", one = "DISABLED", each tagging its container override with a distinguishing env var.
4. PutEvents on that source and poll ListTasks/DescribeTasks until one task per target exists.
5. For the ENABLED task, wait for its attachment of type ElasticNetworkInterface to reach ATTACHED and read details.networkInterfaceId.
6. Call ec2 DescribeNetworkInterfaces(NetworkInterfaceIds=[that eni id]) and read NetworkInterfaces[0].Association.PublicIp.
7. Observe the value is in 127.0.0.0/8 (loopback) rather than a globally routable public IPv4; ipaddress.ip_address(value).is_global is False.
