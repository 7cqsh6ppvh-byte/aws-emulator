Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative
Issue-Key: cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive|_poll_until#12|AssertionError|raise AssertionError(
Issue-Key: cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative|_poll_until#11|AssertionError|raise AssertionError(
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# cloudformation__ec2__ssm: a maintenance-window AUTOMATION task running AWS-StopEC2Instance is reported SUCCESS but never stops the targeted instance

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMaintenanceWindowExecutionTasks

## Description
One root cause, filed from two failing behavioral checks.

Cause 1 of 1: a maintenance window whose registered task has TaskType=AUTOMATION and TaskArn=AWS-StopEC2Instance fires on schedule and is reported terminal-SUCCESS, but the EC2 instance the window's tag-based INSTANCE target resolves to is never stopped. Failing checks: cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive, cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative.

AWS: Smithy (com.amazonaws.ssm): RegisterTaskWithMaintenanceWindow / AWS::SSM::MaintenanceWindowTask accepts TaskType=AUTOMATION with a TaskArn naming an Automation document and MaintenanceWindowAutomationParameters.Parameters; DescribeMaintenanceWindowExecutions reports WindowExecutions[].Status and DescribeMaintenanceWindowExecutionTasks reports WindowExecutionTaskIdentities[].Status, both MaintenanceWindowExecutionStatus (PENDING, IN_PROGRESS, SUCCESS, FAILED, TIMED_OUT, CANCELLING, CANCELLED, SKIPPED_OVERLAPPING). AWS-StopEC2Instance is an AWS-owned Automation runbook whose documented effect is to call ec2:StopInstances on the InstanceId it is given and wait for the instance to reach the stopped state; with Parameters={"InstanceId":["{{RESOURCE_ID}}"]} the window substitutes each resolved target's instance id. A task reported SUCCESS therefore means the runbook ran and its EC2 side effect happened: ec2:DescribeInstances on that instance reports State.Name == "stopped" (recorded behavior for the runbook body; the terminal status values are modelled by the enum above). Conversely, the negative check's premise is that a window task whose ServiceRoleArn names a role ssm.amazonaws.com cannot assume performs no side effect, while the positive-control window in the same stack, whose role is assumable, does stop its own instance.

Emulator: the window fires repeatedly (the positive check observed seven WindowExecutions) and every WindowExecution and every WindowExecutionTaskIdentity is Status="SUCCESS" with StatusDetails absent, with the latest task reported TaskType="AUTOMATION" — yet ec2:DescribeInstances on the window's target reports State.Name == "running" for the whole 420 s budget. The negative check fails the same way on its valid-role positive control: 'positive-control instance stopped by the valid-role MW task not met within 420.0s. Last result: running'. So the AUTOMATION task's status is published without the runbook's EC2 side effect ever being performed, and the emulator cannot distinguish a window task that really ran from one that could not.

Why: a client that uses a maintenance window to drive AWS-owned runbooks — the documented way to schedule instance stop/start, patching and other EC2 maintenance — is told by DescribeMaintenanceWindowExecutions/…ExecutionTasks that the maintenance succeeded while nothing happened to the fleet. Scheduled shutdown windows leave instances running (cost and compliance exposure), and any workflow that gates on the window's SUCCESS status to proceed (verify, release, scale back up) proceeds on a false completion. Because an un-assumable service role produces the same SUCCESS as a working one, a role misconfiguration is also indistinguishable from a healthy window, so the IAM failure mode is silently masked.

Fix: the maintenance-window task runner and its AUTOMATION dispatch path — an AUTOMATION invocation must actually execute the named Automation document against each resolved target and derive the invocation's, task's and window execution's MaintenanceWindowExecutionStatus from that execution, and the AWS-StopEC2Instance runbook's step must perform the ec2:StopInstances call (and its credential/role check) so the instance's State.Name becomes "stopped". Adjacent, but not covering these checks: open issue 20261130T205630Z-ssm-a-maintenance-window-automation-task-is-reported.md (window SUCCESS over a still-InProgress automation execution) and 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md (window execution always SUCCESS regardless of its tasks); neither carries these two checks' replay keys, and the divergence here is specifically the missing EC2 side effect of the runbook a window task starts.

Traces: cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive, cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative.

## Evidence
Failing check 1: cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive [mismatch]

Replay output:
  AssertionError: EC2 instance stopped by MW automation task not met within 420.0s. Last result: {'instance_state': 'running', 'executions': [{'status': 'SUCCESS', 'detail': None} x7], 'latest_tasks': [{'status': 'SUCCESS', 'detail': None, 'type': 'AUTOMATION'}]}

Expected (AWS): with the CFN stack's AWS::SSM::MaintenanceWindow (Schedule cron(0/1 * * * ? *), Duration 1, Cutoff 0), its AWS::SSM::MaintenanceWindowTarget (ResourceType INSTANCE, Targets tag:<key>=<value>) and its AWS::SSM::MaintenanceWindowTask (TaskType AUTOMATION, TaskArn AWS-StopEC2Instance, Parameters InstanceId=[{{RESOURCE_ID}}]) in place and the instance Online in SSM —
  DescribeMaintenanceWindowExecutions(WindowId) -> a WindowExecution that becomes SUCCESS
  DescribeMaintenanceWindowExecutionTasks(WindowExecutionId) -> the AUTOMATION task SUCCESS
  DescribeInstances(InstanceId) -> Reservations[0].Instances[0].State.Name == "stopped"

Actual (emulator): window executions and the AUTOMATION task are SUCCESS, DescribeInstances keeps reporting State.Name == "running" for 420 s.

Failing check 2: cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative [mismatch]

Replay output:
  AssertionError: positive-control instance stopped by the valid-role MW task not met within 420.0s. Last result: 'running'

Expected (AWS): the control window whose ServiceRoleArn names a role ssm.amazonaws.com CAN assume stops its own instance (State.Name == "stopped"), while the window whose role cannot be assumed leaves its instance running — the two legs are distinguishable.

Actual (emulator): the valid-role control instance stays "running" too, so neither leg has an EC2 effect and the negative case is indistinguishable from the positive one.

## Steps to Reproduce
1. CreateStack with: an AWS::EC2::Instance (t3.micro, AL2023 AMI resolved from the SSM public parameter, an IamInstanceProfile carrying AmazonSSMManagedInstanceCore, and a tag tag:sim2real-mw-target=<value>); an AWS::IAM::Role assumable by ssm.amazonaws.com with AmazonSSMMaintenanceWindowRole plus ec2:DescribeInstances/DescribeInstanceStatus/StopInstances; an AWS::SSM::MaintenanceWindow (Schedule "cron(0/1 * * * ? *)", Duration 1, Cutoff 0, AllowUnassociatedTargets false); an AWS::SSM::MaintenanceWindowTarget (WindowId Ref, ResourceType INSTANCE, Targets [{Key: "tag:sim2real-mw-target", Values: [<value>]}]); an AWS::SSM::MaintenanceWindowTask (WindowId Ref, TaskArn "AWS-StopEC2Instance", TaskType "AUTOMATION", ServiceRoleArn Fn::GetAtt role Arn, Priority 1, MaxConcurrency "1", MaxErrors "1", Targets [{Key: "WindowTargetIds", Values: [Ref Target]}], TaskInvocationParameters.MaintenanceWindowAutomationParameters.Parameters {InstanceId: ["{{RESOURCE_ID}}"]}).
2. Wait for CREATE_COMPLETE and poll DescribeInstanceInformation until the instance's PingStatus is Online.
3. Poll DescribeMaintenanceWindowExecutions(WindowId) — WindowExecutions appear and become SUCCESS; DescribeMaintenanceWindowExecutionTasks(WindowExecutionId) reports the AUTOMATION task SUCCESS.
4. Poll DescribeInstances(InstanceIds=[<instance>]) — State.Name stays "running" instead of becoming "stopped".

Replay: run_behavioral_suite and re-run checks cloudformation__ec2__ssm.cfn-deploy-ssm-maintenance-window-targets-ec2-positive and cloudformation__ec2__ssm.cfn-ssm-maintenance-window-missing-service-role-negative.
