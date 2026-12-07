Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecs.deploy-ecs-service-round-trip-then-stack-delete cloudformation__ecs.deploy-ecs-taskset-and-primary-taskset-round-trip-then-stack-delete
Issue-Key: cloudformation__ecs.deploy-ecs-service-round-trip-then-stack-delete|run#45|AssertionError|assert after[0]["status"] == "INACTIVE", (
Issue-Key: cloudformation__ecs.deploy-ecs-taskset-and-primary-taskset-round-trip-then-stack-delete|run#51|AssertionError|assert [s["status"] for s in after] == ["INACTIVE"], (
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# ECS service deleted by a CloudFormation stack delete stays DRAINING and never reaches the terminal INACTIVE status

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteService

## Description
Cause 1 of 1: when a CloudFormation stack delete removes an AWS::ECS::Service (both a plain REPLICA/FARGATE service and an EXTERNAL-deployment-controller service carrying task sets), the service is parked in status DRAINING forever; it never settles to the terminal INACTIVE. Failing check ids: cloudformation__ecs.deploy-ecs-service-round-trip-then-stack-delete, cloudformation__ecs.deploy-ecs-taskset-and-primary-taskset-round-trip-then-stack-delete.

Note: open issue 20261206T234542Z-cloudformation-ec2-ecs-deleteservice-on-an-ecs-service-with-no-running.md describes the same shape of defect under the service token cloudformation__ec2__ecs for check cloudformation__ec2__ecs.cfn-ecs-service-resource-lifecycle; it does not carry these two checks' replay keys, so they are filed here. If that issue's fix settles the status transition, these two checks should re-replay green with it.

AWS: Smithy (ECS) Service.status is documented as ACTIVE | DRAINING | INACTIVE, and DeleteService's documentation states the rule: "When you delete a service, if there are still running tasks that require cleanup, the service status moves from ACTIVE to DRAINING ... After all tasks have transitioned to either STOPPING or STOPPED status, the service status moves from DRAINING to INACTIVE. Services in the DRAINING or INACTIVE status can still be viewed with the DescribeServices API operation." With desiredCount 0, runningCount 0 and no task sets left there is nothing to drain, so the service reaches INACTIVE and DescribeServices reports it with status INACTIVE, an empty failures list, desiredCount 0 and runningCount 0. DRAINING is a transient status only.

Emulator: after the stack reaches DELETE_COMPLETE, ecs:DescribeServices(cluster=<cluster arn>, services=[<service arn>]) returns the service with status 'DRAINING', desiredCount 0, runningCount 0, pendingCount 0, taskSets [], deployments [] — and it stays DRAINING on every subsequent poll. The EXTERNAL-controller variant behaves identically (deploymentController {type: EXTERNAL}, taskSets emptied, status still 'DRAINING').

Why: a client that waits for a deleted service to reach INACTIVE before re-creating a service of the same name, before deleting the cluster, or before declaring the teardown finished never gets the documented terminal signal, even though CloudFormation has reported the resource gone. Because AWS refuses CreateService for a name whose service is still ACTIVE or DRAINING, a permanently DRAINING record makes that service name permanently unusable, and DeleteCluster stays refused while a service is draining.

Fix: the DeleteService handler and the service record's status transition in ECS state — a delete with nothing left to drain must set the terminal INACTIVE status immediately, and a delete that does drain must settle from DRAINING to INACTIVE once the last task is STOPPING/STOPPED (including services whose deploymentController is EXTERNAL, whose task sets are removed by the same delete).

Traces: cloudformation__ecs.deploy-ecs-service-round-trip-then-stack-delete, cloudformation__ecs.deploy-ecs-taskset-and-primary-taskset-round-trip-then-stack-delete.

## Evidence
Expected (AWS): DescribeServices after the stack delete returns failures == [] and the service with status 'INACTIVE' (the taskset check asserts the status list equals exactly ['INACTIVE']).

Actual (emulator):
- deploy-ecs-service-round-trip-then-stack-delete: AssertionError: deleted service status 'DRAINING', expected the documented 'INACTIVE'.
- deploy-ecs-taskset-and-primary-taskset-round-trip-then-stack-delete: AssertionError: DescribeServices(<service arn>) after the stack delete returned [{... 'status': 'DRAINING', 'desiredCount': 0, 'runningCount': 0, 'pendingCount': 0, 'taskSets': [], 'deployments': [], 'deploymentController': {'type': 'EXTERNAL'}, ...}] instead of ['INACTIVE'].

Smithy (ECS): Service.status valid values ACTIVE | DRAINING | INACTIVE; DeleteService docs: "After all tasks have transitioned to either STOPPING or STOPPED status, the service status moves from DRAINING to INACTIVE."

## Steps to Reproduce
1. Build and boot the emulator.
2. Deploy a CloudFormation stack containing a VPC, subnet, security group, an ECS cluster, a task definition and an AWS::ECS::Service (FARGATE, awsvpc network configuration). Repeat with a second stack whose service declares DeploymentController type EXTERNAL plus an AWS::ECS::TaskSet and an AWS::ECS::PrimaryTaskSet.
3. Wait for CREATE_COMPLETE and confirm ecs:DescribeServices reports status 'ACTIVE'.
4. Delete the stack and wait for DELETE_COMPLETE.
5. Call ecs:DescribeServices(cluster=<cluster arn>, services=[<service arn>]) and observe status 'DRAINING' instead of 'INACTIVE'; poll again and observe it never changes.
