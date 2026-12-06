Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__ecs.cfn-ecs-service-resource-lifecycle
Issue-Key: cloudformation__ec2__ecs.cfn-ecs-service-resource-lifecycle|run#37|AssertionError|assert gone["status"] == "INACTIVE", (
Issue-Commit: 5702356b82483e5debf93e9ae4a5331bbb049f60

# DeleteService on an ECS service with no running tasks leaves status DRAINING instead of the terminal INACTIVE

> _Note: this issue was identified against the code base at commit `5702356b82483e5debf93e9ae4a5331bbb049f60`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteService

## Description
Cause 1 of 1: deleting an ECS service that has zero desired and zero running tasks (here via the CloudFormation stack delete of AWS::ECS::Service) parks the service in DRAINING; it never reaches the terminal INACTIVE status.

AWS: Smithy documents Service.status as one of `ACTIVE`, `DRAINING`, `INACTIVE`, and DeleteService's own documentation states the rule: "When you delete a service, if there are still running tasks that require cleanup, the service status moves from ACTIVE to DRAINING ... After all tasks have transitioned to either STOPPING or STOPPED status, the service status moves from DRAINING to INACTIVE. Services in the DRAINING or INACTIVE status can still be viewed with the DescribeServices API operation." With desiredCount 0 and no running tasks there is nothing to clean up, so the service goes straight from ACTIVE to INACTIVE and DescribeServices reports it with status INACTIVE, desiredCount 0, runningCount 0 and no entry in `failures`.

Emulator: after the stack delete completes, DescribeServices(cluster, services=[<service arn>]) returns the service with status `DRAINING`. DRAINING is a transient status in AWS and is never settled here, so the service has no terminal status at all.

Why: a client that waits for a deleted service to reach INACTIVE before re-creating a service of the same name, or before tearing down the cluster, never sees the terminal status; the documented "delete is finished" signal never arrives. Worse, AWS refuses CreateService for a name still in ACTIVE or DRAINING status, so a permanently DRAINING service makes that name unusable forever while the caller has been told by CloudFormation that the resource is gone.

Fix: the DeleteService handler and the service record's status transition in ECS state (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/delete_service.rs) — a delete with no tasks left to drain must set the terminal INACTIVE status, and a delete that does drain must settle to INACTIVE once the last task is STOPPING/STOPPED.

Traces: cloudformation__ec2__ecs.cfn-ecs-service-resource-lifecycle.

## Evidence
Expected (AWS): DescribeServices after the delete returns failures == [] and the service with status 'INACTIVE', desiredCount 0, runningCount 0.

Actual (emulator): AssertionError: a deleted service with no running tasks must read back INACTIVE, got 'DRAINING'

Smithy (ECS): Service.status valid values ACTIVE | DRAINING | INACTIVE; DeleteService docs: "After all tasks have transitioned to either STOPPING or STOPPED status, the service status moves from DRAINING to INACTIVE."

## Steps to Reproduce
1. Build and boot the emulator.
2. Deploy a CloudFormation stack with a VPC, two subnets, a security group, an ECS cluster and an AWS::ECS::Service (launch type FARGATE, awsvpc network configuration, DesiredCount 0) referencing a registered task definition; wait for CREATE_COMPLETE.
3. Confirm ecs:DescribeServices reports the service status 'ACTIVE' with desiredCount 0.
4. Delete the stack and wait for DELETE_COMPLETE.
5. Call ecs:DescribeServices(cluster=<cluster arn>, services=[<service arn>]) and observe status 'DRAINING' instead of 'INACTIVE'; it never changes on subsequent polls.
