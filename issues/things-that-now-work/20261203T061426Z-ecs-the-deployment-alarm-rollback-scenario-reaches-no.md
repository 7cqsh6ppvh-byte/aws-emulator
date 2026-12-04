Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.deep-ecs-3-deploy-fail-metric-alarm-rolls-back-to-rev1-quiet-twin-completes
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.deep-ecs-3-deploy-fail-metric-alarm-rolls-back-to-rev1-quiet-twin-completes|_poll_until#25|Timeout|time.sleep(interval_s)
Issue-Commit: de695604456ea39f6c25ba2d99943fb92a84ad7b

# ecs: the deployment-alarm rollback scenario reaches no verdict — a service with deploymentConfiguration.alarms never gets past its rev1 steady state / first alarm evaluation inside the replay budget, so no OK->ALARM rollback to the previous revision is ever observable

> _Note: this issue was identified against the code base at commit `de695604456ea39f6c25ba2d99943fb92a84ad7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateService

## Description
One net-new root cause, grounded in the one failing ecs check of this run that the replay report marks neither ALREADY FILED nor OWNED.

Cause 1 of 1: the deployment-alarm rollback flow (two services on the same cluster, each with deploymentConfiguration.alarms enabled and rollback enabled, updated from rev1 to rev2 while only the subject's alarm metric is driven into ALARM) makes no gradable progress inside a client's budget. Failing check id: ecs.deep-ecs-3-deploy-fail-metric-alarm-rolls-back-to-rev1-quiet-twin-completes.

AWS: the model (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/com-amazonaws-ecs-amazonec2containerservicev20141113.json) defines the whole surface this flow grades. DeploymentAlarms{alarmNames: StringList @required, rollback: Boolean @required, enable: Boolean @required} is documented as "One of the methods which provide a way for you to quickly identify when a deployment has failed, and then to optionally roll back the failure to the last working deployment... When the alarms are generated, Amazon ECS sets the service deployment to failed. Set the rollback parameter to have Amazon ECS roll back your service to the last completed deployment after a failure", and is usable only when DeploymentController is ECS. DeploymentRolloutState is the enum COMPLETED | FAILED | IN_PROGRESS. UpdateService(service @required, taskDefinition, deploymentConfiguration, ...) -> {service: Service} carries the revision change; DescribeServices reports deployments with their taskDefinition, rolloutState and rolloutStateReason, and runningCount. For the dynamics this is recorded behavior only (documented at AmazonECS/latest/developerguide/deployment-alarm-failure.html): a service created at rev1 settles to a single deployment with rolloutState COMPLETED and runningCount == desiredCount; CreateService must persist the alarms block verbatim (alarmNames == the configured list, enable == true, rollback == true) and DescribeServices must echo it; a deployment alarm must complete its first evaluation and read OK before ECS will react, and ECS reacts only to an OK -> ALARM transition of a named alarm during the deployment's bake window, at which point the rev2 deployment's rolloutState becomes FAILED with a rolloutStateReason naming the alarm, ECS starts a rollback deployment of the last completed revision (rev1), and the service converges back to rev1 with rolloutState COMPLETED; a twin service whose named alarm stays OK for the whole window completes rev2 (rolloutState COMPLETED on the rev2 deployment, no rollback deployment). Every call in this flow is expected to succeed; no refusal is part of this cause.

Emulator: the replay output for this check is exactly `Error: Check timed out after 600.0s` — the harness ceiling, with no assertion text and no traceback. The flow therefore never reaches a graded state: the check's first wait is for both services to show a single deployment of rev1 with rolloutState COMPLETED and runningCount 1 (its own bound is 900 s), its second is for both CloudWatch alarms to complete a first evaluation and read OK (600 s), and only then does it issue the two UpdateService calls to rev2 and drive PutMetricData for the subject leg. None of the rollback contract — rev2 FAILED, a rollback deployment of rev1, convergence back to rev1 COMPLETED, the twin completing rev2 untouched — is ever observed. Related open issues do not cover this: 20261202T130928Z-ecs-3-net-new-causes-the-circuit-breaker.md and 20261127T093558Z-ecs-3-net-new-causes-an-essential-container.md concern circuit-breaker/essential-container rollback, 20261129T011524Z-ecs-2-net-new-causes-stoptask-reports-a.md concerns clock-owed task/deployment transitions, and 20261029T055514Z-cloudwatch-a-slidingwindow-default-metric-alarm-never-transitions.md concerns alarm evaluation; the report binds none of their replay keys to this check, so none of them covers it.

Why: a client relying on AWS's behavior wires a CloudWatch alarm into deploymentConfiguration.alarms precisely so that a bad revision is detected and rolled back automatically, and polls DescribeServices for the outcome. Against this emulator such a client gets no outcome inside an ordinary wait: the service never presents a settled rev1 deployment to deploy over, so a deploy waiter blocks; and because no rollout ever reaches a terminal rolloutState, a failed rollout that should have been rolled back to the last completed revision is indistinguishable from a healthy one, and the positive control (an alarm that stays OK must NOT roll back) is equally unverifiable — the two legs that must diverge both produce nothing.

Fix: the ECS service-deployment state machine and its alarm monitor — the CreateService/UpdateService handlers' persistence and echo of deploymentConfiguration.alarms, the deployment progression that must drive a deployment to runningCount == desiredCount and rolloutState COMPLETED on the emulator's clock rather than owing the transition to a later read, and the monitor that must subscribe to the named alarms for the deployment's window, mark the deployment FAILED with a rolloutStateReason naming the alarm on an OK -> ALARM transition, and (rollback=true) start and complete a rollback deployment of the last completed task definition, while leaving a service whose alarm stays OK to complete normally.

Traces: ecs.deep-ecs-3-deploy-fail-metric-alarm-rolls-back-to-rev1-quiet-twin-completes.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 764/914 passed (83.6%). Service ecs: 475/528 (90%), 53 failed — 52 of those are marked OWNED by an existing issue or ALREADY FILED; this is the one that is not.

Failing check, verbatim from the report:

  #### [mismatch] ecs.deep-ecs-3-deploy-fail-metric-alarm-rolls-back-to-rev1-quiet-twin-completes
  Error: Check timed out after 600.0s

No OWNED-by line and no ALREADY-FILED line accompanies this entry, so no filed issue carries its replay key.

What the check does (from the replayed source), with its own internal bounds:
1. Create a cluster, register two revisions of one family (rev1 'sleep 3600', rev2 'sleep 3601'), and create two CloudWatch alarms on namespace Sim2Real/Behavioral/EcsDeployAlarm, metric DeployErrors, dimensioned Run=<run id> and Leg=subject|twin.
2. CreateService twice (awsvpc Fargate, desiredCount 1, deploymentConfiguration.alarms = {alarmNames: [<that leg's alarm>], enable: True, rollback: True}) at rev1. Assert DescribeServices echoes exactly alarmNames == [alarm], enable is True, rollback is True.
3. Wait (bound 900 s) for both services to show runningCount == 1, exactly one deployment, primary rolloutState == 'COMPLETED' and primary taskDefinition == rev1.
4. Wait (bound 600 s) for cloudwatch:DescribeAlarms(AlarmNames=[subject, twin]) to read {subject: 'OK', twin: 'OK'} — ECS reacts only to an OK -> ALARM transition, not to INSUFFICIENT_DATA -> ALARM.
5. UpdateService both services to rev2, then repeatedly PutMetricData(Value=100.0) for the subject leg only (every 20 s), deliberately not SetAlarmState, while polling DescribeServices (bound 1500 s).
   Expected: the subject's rev2 deployment reaches rolloutState FAILED with a rolloutStateReason naming the alarm, ECS starts a rollback deployment and the subject converges back to rev1 with rolloutState COMPLETED; the twin, whose metric is never written and whose alarm stays OK, completes rev2 with no rollback.

Expected (AWS): all of the above is evaluated.
Actual (emulator): no observation at all — `Check timed out after 600.0s` at the harness ceiling, before step 3/4 could be satisfied and therefore before any UpdateService-to-rev2 outcome existed to grade.

The failure is not a runner defect: the check uses only botocore ecs/cloudwatch calls against the emulator, asserts no account-specific or live-only value, and its verdict is 'mismatch'.

## Steps to Reproduce
Boot the emulator and point botocore ecs and cloudwatch clients at it.

1. ecs:CreateCluster; ecs:RegisterTaskDefinition twice for one family (awsvpc/FARGATE, commands 'sleep 3600' and 'sleep 3601') to get rev1 and rev2.
2. cloudwatch:PutMetricAlarm twice on Namespace='Sim2Real/Behavioral/EcsDeployAlarm', MetricName='DeployErrors', Dimensions=[{Run:<id>},{Leg:'subject'}] and [{Run:<id>},{Leg:'twin'}], TreatMissingData='notBreaching'.
3. ecs:CreateService twice at rev1, desiredCount=1, awsvpc networkConfiguration, deploymentConfiguration={'alarms':{'alarmNames':[<leg alarm>],'enable':True,'rollback':True}}.
   Expected: ecs:DescribeServices echoes deploymentConfiguration.alarms with alarmNames == [<leg alarm>], enable True, rollback True.
4. Poll ecs:DescribeServices for both services.
   Observed: the check is killed at the harness's 600 s ceiling with nothing graded.
   Expected: each service shows runningCount == 1, exactly one deployment, primary rolloutState 'COMPLETED', primary taskDefinition == rev1.
5. Poll cloudwatch:DescribeAlarms(AlarmNames=[subject, twin]).
   Expected: both read StateValue 'OK' after their first evaluation.
6. ecs:UpdateService(cluster, service, taskDefinition=rev2) for both services, then cloudwatch:PutMetricData(Namespace='Sim2Real/Behavioral/EcsDeployAlarm', MetricName='DeployErrors', Dimensions=[{Run:<id>},{Leg:'subject'}], Value=100.0) every 20 s while polling ecs:DescribeServices.
   Expected: the subject's rev2 deployment reaches rolloutState 'FAILED' with a rolloutStateReason naming the breaching alarm, a rollback deployment of rev1 starts, and the subject settles back on rev1 with rolloutState 'COMPLETED'; the twin's rev2 deployment reaches 'COMPLETED' with no rollback deployment.
7. Re-replay the check in trace_ids to confirm.
