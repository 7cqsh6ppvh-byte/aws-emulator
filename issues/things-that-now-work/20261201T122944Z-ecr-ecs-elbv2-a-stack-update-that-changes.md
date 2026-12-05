Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__elbv2.deploy-cfn-updates-service-on-image-tag-change
Issue-Key: ecr__ecs__elbv2.deploy-cfn-updates-service-on-image-tag-change|run#23|AssertionError|assert final_task_arns.isdisjoint(initial_task_arns), (
Issue-Commit: 0b9014e7f91c622cf5bee07c1a90876ef460627d

# ecr__ecs__elbv2: a stack update that changes the ECS task definition's image tag does not roll the service — the old task keeps running and the service stays on revision 1

> _Note: this issue was identified against the code base at commit `0b9014e7f91c622cf5bee07c1a90876ef460627d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
Cause 1 of 1: an UpdateStack that changes the ImageTag parameter of an AWS::ECS::TaskDefinition (an immutable property, so CloudFormation must create a new task-definition revision and update the AWS::ECS::Service that references it) leaves the service running the very same task. After the update completes, ListTasks(desiredStatus='RUNNING') for the service returns the identical task ARN it returned before the update, i.e. no new task was started and no old task was stopped.

AWS: recorded behavior only for CloudFormation's resource-handler sequencing (its providers are not in the Smithy model); the ECS contract behind it is modeled — UpdateService's taskDefinition member replaces the revision the service runs and starts a new deployment, which launches replacement tasks and drains the old ones. So the observable is: after the stack update, the service's `taskDefinition` names the next revision of the same family (`<family>:2` after the initial `<family>:1`) and the set of RUNNING task ARNs is disjoint from the pre-update set, while the ALB target group — unchanged by the update — reports at least one healthy target again (the ARNs, revision names and target addresses come from state, not fixed literals).

Emulator: the stack update reports success and the target group still reports a healthy target, but ListTasks returns the pre-update task ARN unchanged — the service never redeployed. The check fails on the disjointness assertion before it can even check the revision, so the service is still serving the old image.

Why: image-tag-driven deployment — the most common CI/CD rollout for ECS — appears to succeed while nothing is actually replaced. A client that updates its stack to a new image and then waits for the rollout gets a stale task serving the previous image, with no error anywhere to indicate it, and any check that the new revision is live (task ARNs changed, service.taskDefinition at the new revision) silently passes over stale state.

Fix: the CloudFormation AWS::ECS::TaskDefinition / AWS::ECS::Service update path (a changed immutable task-definition property must register a new revision and call the service update with it) together with the ECS service deployment state that must replace running tasks when the service's task definition changes — new tasks started, old tasks stopped and deregistered from the target group.

Traces: ecr__ecs__elbv2.deploy-cfn-updates-service-on-image-tag-change.

## Evidence
Suite report, ### ecr__ecs__elbv2:
`AssertionError: expected the service to redeploy onto new tasks, but {'arn:aws:ecs:us-west-2:000000000000:task/sim2real-xsvc-cl-<id>/00000000000000000000000000000001'} persisted`

Expected: after UpdateStack flips ImageTag 'latest' -> '1-alpine' and the stack reaches UPDATE_COMPLETE, ecs.list_tasks(cluster=<cluster>, serviceName=<service>, desiredStatus='RUNNING') returns task ARNs disjoint from the pre-update set, and ecs.describe_services(...)['services'][0]['taskDefinition'] ends with '<family>:2'.
Actual: the same single task ARN as before the update is still the only RUNNING task (the account id, cluster name and task id shown are per-run values; the diverging fact is that the pre- and post-update RUNNING task sets are identical). The emulator's all-ones task id and 000000000000 account are environment values, not part of the requirement.

## Steps to Reproduce
1. Replay the behavioral suite and re-run the check in trace_ids.
2. CreateStack a template with an ECR pull-through-cache rule, an ECS cluster, an AWS::ECS::TaskDefinition whose container image embeds an `ImageTag` parameter, an AWS::ECS::Service (desiredCount 1, awsvpc/Fargate) wired to an ALB target group, plus the ALB/target group/listener; deploy with ImageTag='latest'.
3. Wait for the target group to report >=1 healthy target, then record ecs.list_tasks(cluster, serviceName, desiredStatus='RUNNING').
4. UpdateStack with the same template and ImageTag='1-alpine'; wait for UPDATE_COMPLETE.
5. Wait for >=1 healthy target again, then re-read ListTasks: on AWS the task ARNs are all new and describe_services reports '<family>:2'; on the emulator the original task ARN is still the only RUNNING task.
