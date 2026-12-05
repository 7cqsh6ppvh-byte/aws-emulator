Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.deployment-circuit-breaker-rolls-back-to-last-good ecs.update-task-protection-extends-existing-expiration ecs.submit-attachment-state-changes-updates-attachment-status
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.deployment-circuit-breaker-rolls-back-to-last-good|_poll_until#27|Timeout|time.sleep(interval_s)
Issue-Key: ecs.update-task-protection-extends-existing-expiration|run#16|Timeout|time.sleep(2)
Issue-Key: ecs.submit-attachment-state-changes-updates-attachment-status|_poll_until#14|Timeout|last = probe()
Issue-Commit: 5a3ae73e2d2c3345affb720d676a0ed31aeb0d86

# ecs: 3 net-new causes — the circuit-breaker rollback, task-protection expiration refresh and ENI attachment ATTACHING→ATTACHED lifecycles never become observable

## Resolution

Cause 1 (the deployment circuit breaker's failure and rollback) already passes against the
emulator as it now stands: the breaker fails a rollout whose launches are lost and rolls the
service back to the last completed deployment, and the replay key it carries reports `fixed`
with no change made here.

Cause 3 is FIXED here. The step that takes a task's `ElasticNetworkInterface` attachment to
`ATTACHED` is the one the container AGENT on the host completes and reports, so Amazon ECS
leaves the attachment `ATTACHING` while that report is outstanding: an interface of a task
placed on a container instance of this account now stays `ATTACHING` for a window that
OUTLASTS the interval a client re-reads a task at (the 6 s of the `tasks-running` /
`tasks-stopped` waiters AWS ships for this service), and only after it does the emulator stand
in for an agent that never reported, so no task is stranded. A report of `ATTACHED` applies to
the attachment it named — `DescribeTasks` reports it — and brings the task's
`PROVISIONING` -> `PENDING` forward to the instant of the report, because the attach is what
that move was waiting for. A task on the infrastructure Amazon Web Services manages has no
agent of this account to wait for and is attached a step at a time as before.

Cause 2 remains DECLINED, as it was in the two issues that filed it before
(`20261111T010150Z-ecs-4-net-new-causes-essential-container-exit-runtask.md` and
`20261125T221450Z-ecs-the-service-scheduler-never-converges-5-net.md`): it is a per-run clock
value whose rule the emulator already implements. Every call that turns protection on stores
the instant of that call plus the period it named (120 minutes when it names none), replacing
whatever window the task held, and every read answers that one stored instant — pinned over
the periods the member publishes, including the SAME period re-applied, by
`services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/tests/all/task_protection_scale_in.rs::protecting_a_task_resets_its_expiry_from_the_call_that_protected_it`.
Its check reaches a RUNNING service task within a second and then holds for over 56 s polling
`GetTaskProtection` and asserting the date does not drift, which the emulator satisfies, so
its own 60 s budget ends it before the second `UpdateTaskProtection` is ever made. No emulator
change shortens that hold.

> _Note: this issue was identified against the code base at commit `5a3ae73e2d2c3345affb720d676a0ed31aeb0d86`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateService

## Description
Three net-new ECS causes, each grounded in a failing behavioral check that is cut at the replay harness's 60 s cap because the emulator never advances the state the check waits on. None of these three check ids is carried by an open issue (the suite report marks neither of them ALREADY FILED nor OWNED). Open issues that look adjacent but do NOT cover these replay keys are named per cause.

Cause 1 of 3: the deployment circuit breaker never fails a crash-looping deployment and never rolls the service back.
AWS: Smithy: DeploymentConfiguration.deploymentCircuitBreaker (DeploymentCircuitBreaker{enable, rollback}) — modeled doc: "The deployment circuit breaker determines whether a service deployment will fail if the service can't reach a steady state. If it is turned on, a service deployment will transition to a failed state and stop launching new tasks. You can also configure Amazon ECS to roll back your service to the last completed deployment after a failure." So for a rolling-update (ECS) service created with deploymentCircuitBreaker {enable:true, rollback:true}: (a) the service first converges — runningCount reaches desiredCount and the PRIMARY deployment reaches rolloutState COMPLETED; (b) after UpdateService moves it to a revision whose essential container exits non-zero, that deployment reaches rolloutState FAILED with a rolloutStateReason attributing the failure to the circuit breaker (AWS's fixed text is of the form "ECS deployment circuit breaker: task failed to start.", with the task/deployment identifiers as the variable parts); (c) ECS then autonomously re-promotes the last known-good task definition as PRIMARY with rolloutState COMPLETED and runningCount back at desiredCount, and ListTasks/DescribeTasks show no RUNNING task of the rejected revision.
Emulator: none of that is reachable. The check is killed at the 60 s cap while still on its FIRST wait — "the good revision converges to a COMPLETED rollout with 1 running task" (its own budget is 900 s) — so the FARGATE service never places a RUNNING task and the PRIMARY deployment never reaches COMPLETED; consequently no FAILED rolloutState, no circuit-breaker rolloutStateReason and no rollback are ever produced. Replay verdict: mismatch, "Check timed out after 60.0s".
Why: a client that enables the circuit breaker to get automatic protection against a bad revision sees a deployment that neither completes nor fails — DescribeServices never reports a terminal rolloutState, so deploy tooling that waits for services-stable or for a FAILED rollout hangs, and a bad revision is never rolled back.
Fix: the ECS service scheduler / deployment state machine that owns deployment rolloutState, rolloutStateReason and circuit-breaker evaluation, plus the task placement that makes runningCount track desiredCount. Adjacent but non-covering open issues: 20261127T093558Z-ecs-3-net-new-causes-an-essential-container.md and 20261126T174146Z-ecs-logs-the-health-check-deployment-circuit-breaker.md (different check ids, health-check-driven variants).
Traces: ecs.deployment-circuit-breaker-rolls-back-to-last-good.

Cause 2 of 3: re-applying UpdateTaskProtection with the same expiresInMinutes does not move expirationDate forward, because the protected task never exists.
AWS: Smithy: UpdateTaskProtection(cluster required, tasks required, protectionEnabled required, expiresInMinutes) -> {protectedTasks: ProtectedTask{taskArn, protectionEnabled, expirationDate}, failures}; expiresInMinutes doc: "you can specify the duration for task protection in minutes ... from 1 minute to up to 2,880 minutes (48 hours) ... After this time period lapses, protectionEnabled will be reset to false", default 120 minutes. The grant is counted from the time of the call, so a second UpdateTaskProtection with the same expiresInMinutes issued N seconds later returns an expirationDate about N seconds later than the first, and GetTaskProtection reports that same persisted date (not the echo of the first grant). Between the two calls, with no intervening call, GetTaskProtection must report a stable expirationDate (no drift) and protectionEnabled true.
Emulator: unobservable — the check is cut at the 60 s cap. Its first blocking wait is _wait_for_running_tasks (own budget 420 s) on a 1-task FARGATE service running `sleep 3600`, i.e. the emulator never places a RUNNING task for the service, so UpdateTaskProtection/GetTaskProtection are never reached for a real task ARN and the expiration-refresh semantics are never exercised. Replay verdict: mismatch, "Check timed out after 60.0s".
Why: scale-in protection is the mechanism a long-running job uses to survive deployments and Service Auto Scaling scale-in. A client that re-arms protection periodically depends on each call resetting the window from now; if the window is pinned to the first grant (or no protectable task is ever produced), the task loses protection while the client believes it is protected, and GetTaskProtection cannot be used to verify it.
Fix: the ECS service scheduler / task placement that makes a FARGATE service's task reach lastStatus RUNNING, and the UpdateTaskProtection handler + task-protection state that must stamp expirationDate as now + expiresInMinutes on every call and persist it for GetTaskProtection to read (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/update_task_protection.rs). Adjacent but non-covering open issue: 20261125T221450Z-ecs-the-service-scheduler-never-converges-5-net.md (different check ids; it does not carry this replay key).
Traces: ecs.update-task-protection-extends-existing-expiration.

Cause 3 of 3: an awsvpc task's ElasticNetworkInterface attachment never reaches ATTACHING, so SubmitAttachmentStateChanges can never move it to ATTACHED.
AWS: Smithy: Attachment{id, type, status, details}; status doc lists the valid values "PRECREATED, CREATED, ATTACHING, ATTACHED, DETACHING, DETACHED, DELETED, FAILED". SubmitAttachmentStateChanges(cluster, attachments required) -> {acknowledgment}, errors AccessDeniedException(403), ClientException(400), ClusterNotFoundException(400), InvalidParameterException(400), ServerException(500). Recorded behavior: for a task launched with launchType EC2 and an awsvpcConfiguration on a registered container instance, DescribeTasks exposes exactly one attachment of type ElasticNetworkInterface whose status ECS itself advances to ATTACHING; the agent then reports ATTACHED via SubmitAttachmentStateChanges and DescribeTasks reflects status ATTACHED on that same attachment id.
Emulator: the check is cut at the 60 s cap while polling DescribeTasks for the first attachment to be ElasticNetworkInterface/ATTACHING, so the attachment is never presented in ATTACHING and the agent-reported ATTACHED transition is never applied or readable. Replay verdict: mismatch, "Check timed out after 60.0s".
Why: the ENI attachment status is how a caller (and the ECS agent) knows a task's networking is actually wired; a task whose attachment never leaves its initial status looks permanently un-networked, and an agent's SubmitAttachmentStateChanges report is silently lost instead of being reflected by DescribeTasks.
Fix: the task-attachment state machine that creates and advances a task's ElasticNetworkInterface attachment (PRECREATED -> ATTACHING) together with the SubmitAttachmentStateChanges handler that must apply a reported status to the named attachmentArn and make it visible to DescribeTasks (services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/submit_attachment_state_changes.rs). Adjacent but non-covering open issues: 20261105T143800Z-ecs-2-net-new-causes-containers-never-execute.md (owns the sibling checks ecs.submit-attachment-state-change-updates-attachment-status and ecs.submit-attachment-state-changes-updates-eni-status, NOT this one) and 20261125T220330Z-ecs-events-iam-an-eventbridge-launched-fargate-task-69d179.md (EventBridge-launched task, attachment settles DELETED).
Traces: ecs.submit-attachment-state-changes-updates-attachment-status.

## Evidence
Suite: 764/914 passed. All three failures are verdict 'mismatch' with the harness detail "Check timed out after 60.0s", i.e. the emulator answered the calls but never advanced the observed state.

Cause 1 — ecs.deployment-circuit-breaker-rolls-back-to-last-good:
  Expected: CreateService(launchType=FARGATE, desiredCount=1, deploymentConfiguration.deploymentCircuitBreaker={enable:true,rollback:true}) converges to runningCount=1 with PRIMARY deployment rolloutState=COMPLETED; after UpdateService to a revision whose essential container runs `sh -c "exit 1"`, that deployment reaches rolloutState=FAILED with rolloutStateReason containing "circuit breaker"; then PRIMARY returns to the good taskDefinition with rolloutState=COMPLETED, runningCount=1 and no RUNNING task on the bad revision.
  Actual: nothing converges. The check dies at the 60 s cap inside its first poll ('the good revision converges to a COMPLETED rollout with 1 running task', 900 s budget), so no FAILED rolloutState, no circuit-breaker rolloutStateReason and no rollback are ever emitted.

Cause 2 — ecs.update-task-protection-extends-existing-expiration:
  Expected: UpdateTaskProtection(protectionEnabled=true, expiresInMinutes=10) returns protectedTasks[0].protectionEnabled=true with an expirationDate; GetTaskProtection reports that same date, stable (|delta| < 5 s) while no call intervenes; a second identical UpdateTaskProtection ~N s later returns an expirationDate shifted forward by ~N s (delta > 0, |delta - elapsed| < 45 s); GetTaskProtection then reports the second date (|delta| < 5 s). failures empty throughout.
  Actual: never reached. The check is cut at the 60 s cap on its first blocking wait, _wait_for_running_tasks(count=1, timeout_s=420) on a FARGATE service running `sleep 3600` — the emulator produces no RUNNING task to protect.

Cause 3 — ecs.submit-attachment-state-changes-updates-attachment-status:
  Expected: after RunTask(launchType=EC2, awsvpcConfiguration) on a registered container instance, DescribeTasks shows attachments[0].type=='ElasticNetworkInterface' with status 'ATTACHING'; SubmitAttachmentStateChanges(attachments=[{attachmentArn, status:'ATTACHED'}]) is acknowledged and DescribeTasks then reports that attachment's status as 'ATTACHED'.
  Actual: the poll for attachments[0].status=='ATTACHING' never succeeds; the check is killed at the 60 s cap, so the ATTACHED transition is never submitted or observed.

## Steps to Reproduce
Replay the three behavioral checks against the emulator:
  1. ecs.deployment-circuit-breaker-rolls-back-to-last-good — CreateCluster; RegisterTaskDefinition twice (FARGATE/awsvpc, command `sh -c "sleep 3600"` then `sh -c "exit 1"`); CreateService with deploymentCircuitBreaker {enable:true, rollback:true}, desiredCount=1; poll DescribeServices for runningCount==1 and PRIMARY rolloutState==COMPLETED; UpdateService to the bad revision; poll for that deployment's rolloutState==FAILED with a rolloutStateReason naming the circuit breaker; poll for PRIMARY back on the good revision with rolloutState==COMPLETED and runningCount==1; ListTasks/DescribeTasks must show only the good revision.
  2. ecs.update-task-protection-extends-existing-expiration — CreateCluster; RegisterTaskDefinition (FARGATE/awsvpc, `sleep 3600`); CreateService desiredCount=1; wait for a RUNNING task; UpdateTaskProtection(protectionEnabled=true, expiresInMinutes=10); poll GetTaskProtection for a stable expirationDate; after ~70 s call UpdateTaskProtection again with the same expiresInMinutes and compare expirationDate shift to elapsed time; confirm with GetTaskProtection.
  3. ecs.submit-attachment-state-changes-updates-attachment-status — CreateCluster; RegisterContainerInstance with a genuine instance identity document/signature; RegisterTaskDefinition (awsvpc); RunTask(launchType=EC2, awsvpcConfiguration); poll DescribeTasks until attachments[0] is an ElasticNetworkInterface in ATTACHING; SubmitAttachmentStateChanges that attachment to ATTACHED; re-read DescribeTasks and assert status ATTACHED.
