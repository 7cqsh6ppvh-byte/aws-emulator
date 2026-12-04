Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.deploy-ecs-task-role-trust-policy-cfn
Issue-Key: autoscaling__ecs__elbv2.deploy-ecs-task-role-trust-policy-cfn|_poll_until#14|Timeout|last = probe()
Issue-Commit: 3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085

# autoscaling__ecs__elbv2: the CloudFormation-deployed Fargate execution-role-trust scenario reaches no verdict — the check is killed at its 60 s cap with no task ever placed

> _Note: this issue was identified against the code base at commit `3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTasks

## Description
Cause 1 of 1: the deploy-ecs-task-role-trust-policy-cfn scenario never produces a graded step. The check deploys a single CloudFormation stack (AWS::EC2::SecurityGroup, AWS::IAM::Role trusting ecs-tasks.amazonaws.com with AmazonECSTaskExecutionRolePolicy attached, AWS::Logs::LogGroup, AWS::ECS::Cluster, AWS::ECS::TaskDefinition with FARGATE/awsvpc/awslogs, AWS::ECS::Service with DesiredCount=1) and then polls ECS for a placed task, for that task's lastStatus, and CloudWatch Logs for the container's log events. The emulator never advances that walk: the check is cut off at the harness's 60 s budget with no verdict on any of its assertions.

AWS: Smithy (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113) — ListTasks takes cluster+serviceName and returns taskArns; DescribeTasks returns tasks[].lastStatus. Recorded behavior only for the lifecycle: after the stack reaches CREATE_COMPLETE, an ECS service with DesiredCount=1 and LaunchType=FARGATE places a task within seconds, ListTasks(cluster, serviceName) then returns at least one taskArn, DescribeTasks reports that task progressing PROVISIONING→PENDING→RUNNING (and, had the execution role NOT trusted ecs-tasks.amazonaws.com, STOPPED with a stopped reason naming the role), and the awslogs driver then delivers the container's output to the stack's log group under the 'app' stream prefix. Every one of those reads answers promptly; none of them is a long poll.

Emulator: nothing in that chain settles inside the budget. The failure is a cut-off, so the exact stalled read is not pinned down by the replay: either the stack never reaches CREATE_COMPLETE (so _deploy_cfn is still polling DescribeStacks), or the CFN-created AWS::ECS::Service exists but places no task (ListTasks stays empty), or a placed task never leaves a non-terminal lastStatus (DescribeTasks never returns RUNNING or STOPPED). Whichever it is, the emulator holds a client in an unbounded poll where AWS answers, and the execution-role trust contract this check exists to exercise (role trusted ⇒ task RUNNING and logs delivered) is never exercised at all.

Why: a client cannot tell a correct task-execution-role trust policy from a broken one against this emulator — the positive path never reaches RUNNING, so the negative it is contrasted with is meaningless, and any CI gate built on "deploy the stack, wait for the service's task" hangs instead of passing or failing.

Fix: the CloudFormation AWS::ECS::Service/AWS::ECS::TaskDefinition provisioning path and the ECS service scheduler state it writes (the task placement that makes ListTasks non-empty and drives DescribeTasks' lastStatus to a terminal launch state), plus the awslogs delivery into the stack's log group. Open issues cover similar but different ground and do not cover this check: 20261113T124512Z-cloudformation-ecs-elbv2-an-aws-ecs-service-in.md (a CFN-created service unknown to DescribeServices), 20261114T080626Z-cloudformation-ecs-elbv2-five-cloudformation-ecs-alb-scenarios.md (five CFN ECS+ALB scenarios cut off at 60 s), and 20261129T000556Z-autoscaling-ecs-elbv2-the-asg-launch-eventbridge-pattern.md (the EventBridge pattern differential of this same service group).

Traces: autoscaling__ecs__elbv2.deploy-ecs-task-role-trust-policy-cfn.

## Evidence
Expected (AWS): _deploy_cfn returns CREATE_COMPLETE with outputs ClusterOut/ServiceOut/LogGroupOut; ListTasks(cluster, serviceName) returns >= 1 taskArn within ~180 s; DescribeTasks reports lastStatus RUNNING (the execution role trusts ecs-tasks.amazonaws.com); FilterLogEvents on the stack's log group with logStreamNamePrefix='app' returns >= 1 event.

Actual (emulator): "Check timed out after 60.0s" — the check is killed before any of those assertions is reached, so no step of the scenario (stack convergence, task placement, lastStatus, log delivery) returns a verdict. No error code or response body is produced to compare: the divergence is that the awaited state is never reached and the reads never settle.

## Steps to Reproduce
1. Create a stack from the check's template: an AWS::IAM::Role whose AssumeRolePolicyDocument allows sts:AssumeRole for Service ecs-tasks.amazonaws.com with ManagedPolicyArns [arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy], an AWS::Logs::LogGroup, an AWS::ECS::Cluster, an AWS::ECS::TaskDefinition (RequiresCompatibilities [FARGATE], NetworkMode awsvpc, Cpu 256, Memory 512, ExecutionRoleArn = !GetAtt Role.Arn, one container with the awslogs driver pointing at the log group and stream prefix 'app'), and an AWS::ECS::Service (DesiredCount 1, LaunchType FARGATE, awsvpc network configuration on a default-VPC subnet and a stack-created security group).
2. Wait for CREATE_COMPLETE and read outputs ClusterOut / ServiceOut / LogGroupOut.
3. Poll ListTasks(cluster=ClusterOut, serviceName=ServiceOut) for >= 1 taskArn.
4. Poll DescribeTasks(cluster, tasks=[arn]) for lastStatus in {RUNNING, STOPPED}.
5. Poll FilterLogEvents(logGroupName=LogGroupOut, logStreamNamePrefix='app') for >= 1 event.
6. Observe that the walk never advances: the scenario is still polling when its budget expires, where AWS reaches RUNNING with delivered log events.
