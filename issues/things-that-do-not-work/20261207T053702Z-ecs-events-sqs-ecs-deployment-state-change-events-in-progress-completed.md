Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__events__sqs.ecs-deployment-state-change-events-deliver-in-progress-then-failed
Issue-Key: ecs__events__sqs.ecs-deployment-state-change-events-deliver-in-progress-then-failed|_settle_rule#11|Timeout|time.sleep(interval_s)
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# ECS Deployment State Change events (IN_PROGRESS / COMPLETED / FAILED) are never delivered through EventBridge to an SQS target

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateService

## Description
Cause 1 of 1: a service deployment driven through the emulator never produces the observable sequence the check waits on — the EventBridge "ECS Deployment State Change" events for SERVICE_DEPLOYMENT_IN_PROGRESS / SERVICE_DEPLOYMENT_COMPLETED on a healthy deployment and SERVICE_DEPLOYMENT_FAILED on a deployment the circuit breaker fails — so the check exhausts its replay budget waiting. Failing check id: ecs__events__sqs.ecs-deployment-state-change-events-deliver-in-progress-then-failed.

AWS: recorded behavior and the ECS developer guide (Service deployment state change events, https://docs.aws.amazon.com/AmazonECS/latest/developerguide/ecs_service_deployment_events.html): a deployment emits events on the default event bus with source 'aws.ecs' and detail-type 'ECS Deployment State Change'; detail.eventName is SERVICE_DEPLOYMENT_IN_PROGRESS then SERVICE_DEPLOYMENT_COMPLETED with detail.eventType 'INFO' for a healthy rollout, and a deployment stopped by the deployment circuit breaker emits SERVICE_DEPLOYMENT_FAILED with detail.eventType 'ERROR' and detail.deploymentId naming the failed deployment; resources carries the service ARN. A rule matching that pattern with an SQS queue target delivers each event to the queue. The recording completes the healthy leg (steady state) and the failing leg (bad image tag -> circuit breaker -> rollback) and reads the events off the queue.

Emulator: with the EventBridge rule and SQS target created BEFORE the service, the check is killed at the 60 s replay budget ("Check timed out after 60.0s") — the awaited condition (service reaching steady state and/or the deployment-state-change events arriving on the queue, internal deadlines 900 s/1500 s/600 s) is never satisfied. Hypothesis: the ECS deployment lifecycle emits no 'ECS Deployment State Change' events at all (the sibling check for ECS Service Action events is already filed as 20261206T073601Z-ecs-events-sqs-no-ecs-service-action-event--r2.md, so the deployment-event family is likewise unemitted), leaving the queue empty forever; a deployment that never progresses to steady state or never trips the circuit breaker on an unpullable image tag produces the same stall.

Why: deployment eventing is the supported way to react to rollouts without polling — pipelines gate promotion on SERVICE_DEPLOYMENT_COMPLETED and page on SERVICE_DEPLOYMENT_FAILED. Against the emulator those rules never fire, so a deployment that failed is never reported and a client that waits for the completion event blocks indefinitely instead of being told the rollout is done.

Fix: the ECS service-deployment state machine and its EventBridge emission path (the deployment lifecycle that must publish source 'aws.ecs', detail-type 'ECS Deployment State Change' with detail.eventName/eventType/deploymentId and the service ARN in resources onto the default bus), plus the circuit-breaker path that must fail and roll back a deployment whose task definition references an unpullable image tag.

Traces: ecs__events__sqs.ecs-deployment-state-change-events-deliver-in-progress-then-failed.

## Evidence
Expected (AWS): messages on the SQS target queue carrying detail-type 'ECS Deployment State Change' with detail.eventName SERVICE_DEPLOYMENT_IN_PROGRESS and SERVICE_DEPLOYMENT_COMPLETED (detail.eventType 'INFO') for the healthy deployment, then SERVICE_DEPLOYMENT_FAILED (detail.eventType 'ERROR') naming the failed deploymentId after the circuit breaker fails the deployment that uses image tag 'sim2real-no-such-tag'.

Actual (emulator): Check timed out after 60.0s — the deployment/event condition is never reached (check-internal budgets: steady state 900 s, failed deployment 1500 s, rollback 1200 s, event arrival 600 s). No 'ECS Deployment State Change' message is observed on the queue.

## Steps to Reproduce
1. Build and boot the emulator.
2. Ensure the ECS service-linked role exists; create a public subnet + security group and an ECS cluster.
3. RegisterTaskDefinition twice in one family: a good revision (image busybox:latest) and a bad revision (image busybox:sim2real-no-such-tag).
4. Create an EventBridge rule matching {"source": ["aws.ecs"], "detail-type": ["ECS Deployment State Change"], "resources": [<service arn>]} with an SQS queue target and the queue policy allowing events.amazonaws.com.
5. CreateService with the good revision and the deployment circuit breaker enabled; wait for steady state and read the queue.
6. Observe that no message with detail-type 'ECS Deployment State Change' (eventName SERVICE_DEPLOYMENT_IN_PROGRESS / SERVICE_DEPLOYMENT_COMPLETED) ever arrives; then UpdateService to the bad revision and observe no SERVICE_DEPLOYMENT_FAILED event and no circuit-breaker failure.
