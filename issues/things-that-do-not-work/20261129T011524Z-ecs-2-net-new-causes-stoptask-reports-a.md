Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.stop-task-malformed-identifier-and-overlong-reason-rejected ecs.run-task-windows-fargate-platform-refuses-firelens-task-definition-rejected ecs.service-deployment-events-ordered
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.stop-task-malformed-identifier-and-overlong-reason-rejected|run#35|AssertionError|assert got == ("InvalidParameterException", message), (
Issue-Key: ecs.run-task-windows-fargate-platform-refuses-firelens-task-definition-rejected|_stopped#52|AssertionError|raise AssertionError(
Issue-Key: ecs.service-deployment-events-ordered|_poll_until#18|Timeout|time.sleep(interval_s)
Issue-Commit: a683f8311719090b58baa5d52d8795a15e8ca76e

# ecs: 2 net-new causes — StopTask reports a foreign-service task ARN as a bad taskId length, and clock-owed task/deployment transitions never settle

> _Note: this issue was identified against the code base at commit `a683f8311719090b58baa5d52d8795a15e8ca76e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopTask

## Description
Two root causes, grounded in 3 failing checks the suite report lists under `### ecs`, none of them marked "ALREADY FILED" or "OWNED by" an open issue.

Cause 1 of 2: StopTask given a task identifier that is a well-formed ARN of a DIFFERENT service refuses with the wrong message — it reports the bare-id length rule instead of naming the ARN's service.

  AWS: Smithy (com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113) models StopTask with required input member `task` (String), documented as "The full Amazon Resource Name (ARN) of the task", and the error InvalidParameterException (HTTP 400, "The specified parameter isn't valid. Review the available parameters for the API request"). The precise wording of each malformed-identifier class is recorded behavior only; the recording shows ECS judging the SHAPE of the identifier before resolving it, with a distinct message per class: a bare id of the wrong length answers HTTP 400 InvalidParameterException "taskId length should be one of [32,36]"; an ARN whose resource part ends in a separator answers HTTP 400 InvalidParameterException "Invalid identifier: ARN ends with a separator"; and an ARN whose SERVICE field is not `ecs` (e.g. `arn:aws:sqs:<region>:<account>:task/<cluster>/<32-hex id>`) answers HTTP 400 InvalidParameterException "Invalid service in ARN". All three messages are fixed text with no variable part; which one applies is decided by the identifier the request carries.

  Emulator: the first two classes are answered correctly, but a task reference carrying another service's ARN is answered HTTP 400 InvalidParameterException with the message "taskId length should be one of [32,36]" instead of "Invalid service in ARN" — the identifier is length-checked as if it were a bare task id rather than parsed as an ARN whose service field is wrong.

  Why: the two refusals mean different things. "Invalid service in ARN" tells a caller it passed an identifier belonging to another service (a wiring/config bug it can locate); "taskId length should be one of [32,36]" tells it the 32/36-character id rule was broken, which is false for a 60+ character ARN and sends the caller looking at id truncation. Clients and tooling that branch on the message text (or surface it to operators) misdiagnose the request.

  Fix: the StopTask request-shape validation — `crate::state::task_reference_shape_violation`, called from `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/stop_task.rs` (the shape check at the top of `handle`, before the cluster is resolved): an identifier that parses as an ARN must have its service field checked and be refused with "Invalid service in ARN" when it is not `ecs`, ahead of any bare-id length rule.

  Traces: ecs.stop-task-malformed-identifier-and-overlong-reason-rejected.

Cause 2 of 2: transitions the emulator's clock owes — a task reaching STOPPED after its essential container exited, and a service deployment settling into a new PRIMARY record — do not complete, so lifecycle observations never reach their terminal state.

  AWS: Smithy models the Task lifecycle statuses observed through DescribeTasks (`lastStatus`/`desiredStatus`), and the per-deployment tracking surface ListServiceDeployments (readonly, `service`+`cluster` input, `serviceDeployments` output) / DescribeServiceDeployments (`serviceDeploymentArns` -> `serviceDeployments` with `createdAt`), together with UpdateService's `forceNewDeployment` (Boolean, default false). Recorded behavior: a Fargate task whose essential container exits leaves RUNNING, passes through DEACTIVATING, and reaches `lastStatus` STOPPED with `stopCode` EssentialContainerExited promptly — STOPPED is a terminal state that always arrives, not a state the task can sit short of; and each UpdateService(forceNewDeployment=true) on a converged service mints a NEW deployment (a new PRIMARY `deployments[]` entry whose id differs from the previous one and whose runningCount reaches desiredCount with pendingCount 0) and one corresponding ListServiceDeployments record, each with its own distinguishable `createdAt`, listed newest-first.

  Emulator: neither terminal condition is reached inside the window the replay observes. A Linux Fargate task whose `app` container ran `echo` and exited is still reported with `lastStatus` 'DEACTIVATING' and never STOPPED; and the deployment walk (CreateService with desiredCount 1, then three UpdateService(forceNewDeployment=true) rounds, each waiting for a new settled PRIMARY deployment id and for the ListServiceDeployments count to grow by one) makes no progress and the check is cut off at its 60s ceiling without a verdict. Hypothesis: the DEACTIVATING->STOPPED step and the new-deployment settlement are both "owed by the clock" (see the `advance_clock` contract documented in `src/state.rs` and referenced from `src/ops/stop_task.rs` and `src/ops/list_service_deployments.rs`) and the due instants are either never set for these paths or set far beyond any plausible observation window.

  Why: every client that waits on a terminal state hangs. `aws ecs wait tasks-stopped`, a CI job polling DescribeTasks for STOPPED, a deployment gate polling ListServiceDeployments/DescribeServiceDeployments after forceNewDeployment, and anything reading `stopCode`/`stoppedReason` to decide why a task ended all block until their own timeout and then report a false failure, even though the work they describe has finished.

  Fix: the clock/state machine in `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state.rs` (`advance_clock` and the per-task `stopped_due_at` / per-deployment settlement bookkeeping it materialises) — a task that has entered DEACTIVATING must always have a due instant that carries it to STOPPED with its stop record, and an UpdateService that starts a new deployment must mint a distinct deployment id plus its ServiceDeployment record and let it converge, so ListServiceDeployments/DescribeServiceDeployments report one newest-first record per update.

  Traces: ecs.run-task-windows-fargate-platform-refuses-firelens-task-definition-rejected, ecs.service-deployment-events-ordered.

## Evidence
Cause 1 — expected (AWS): `aws ecs stop-task --cluster <c> --task arn:aws:sqs:<region>:<account>:task/<c>/<32-hex> --reason malformed` answers HTTP 400 InvalidParameterException with Message "Invalid service in ARN". (The same call with a 31-character bare id answers "taskId length should be one of [32,36]" and with `arn:aws:ecs:<region>:<account>:task/<c>/` answers "Invalid identifier: ARN ends with a separator" — both of which the emulator already matches.)

Cause 1 — actual (emulator):

  File "check_ecs_stop_task_malformed_identifier_and_overlong_reason_rejected.py", line 212, in run
    assert got == ("InvalidParameterException", message)
  AssertionError: StopTask with an ARN of another service answered ('InvalidParameterException', 'taskId length should be one of [32,36]')

(The region, account, cluster name and task id in the probe ARN are this run's values; the requirement is the fixed message "Invalid service in ARN" for any task reference whose ARN service field is not `ecs`.)

Cause 2 — expected (AWS): a Fargate task whose essential container has exited reaches DescribeTasks `lastStatus` STOPPED with `stopCode` EssentialContainerExited; and after CreateService(desiredCount=1) plus three UpdateService(forceNewDeployment=true) rounds, DescribeServices reports a new settled PRIMARY deployment id per round and ListServiceDeployments returns three records (newest-first, distinct `createdAt`).

Cause 2 — actual (emulator):

  File "check_ecs_run_task_windows_fargate_platform_refuses_firelens_task_definition_rejected.py", line 71, in _stopped
  AssertionError: task did not reach STOPPED within 1.0s; last status 'DEACTIVATING'

  ecs.service-deployment-events-ordered
  Error: Check timed out after 60.0s

(The exhausted remaining budget and the 60s ceiling are per-run values; what is recorded is that the task was still at DEACTIVATING rather than STOPPED, and that the deployment walk — whose own internal waits allow 180s per round — produced no settled new PRIMARY deployment or ListServiceDeployments growth at all before it was cut off.)

## Steps to Reproduce
Cause 1:
1. `aws ecs create-cluster --cluster-name <c>`; `register-task-definition` a FARGATE/awsvpc family (cpu 256, memory 512, one container `sleep 600`); `run-task --cluster <c> --launch-type FARGATE --platform-version 1.4.0 --network-configuration awsvpcConfiguration={subnets=[<subnet>],assignPublicIp=ENABLED}`; wait for lastStatus RUNNING and note the 32-hex task id.
2. `aws ecs stop-task --cluster <c> --task <first 31 chars of the id> --reason malformed` -> InvalidParameterException "taskId length should be one of [32,36]" (matches today).
3. `aws ecs stop-task --cluster <c> --task arn:aws:ecs:<region>:<account>:task/<c>/ --reason malformed` -> InvalidParameterException "Invalid identifier: ARN ends with a separator" (matches today).
4. `aws ecs stop-task --cluster <c> --task arn:aws:sqs:<region>:<account>:task/<c>/<task id> --reason malformed` -> AWS: InvalidParameterException "Invalid service in ARN"; emulator: InvalidParameterException "taskId length should be one of [32,36]".

Cause 2:
1. With the same cluster, `run-task` a FARGATE task whose essential container exits immediately (e.g. command `/bin/sh -c 'echo routed-line'`).
2. Poll `aws ecs describe-tasks --cluster <c> --tasks <arn>`: on AWS lastStatus reaches STOPPED with stopCode EssentialContainerExited; on the emulator it is reported 'DEACTIVATING' and does not advance.
3. `create-service --cluster <c> --service-name <s> --task-definition <td> --desired-count 1 --launch-type FARGATE --network-configuration ...`; wait for the PRIMARY deployment to report runningCount == desiredCount and pendingCount 0.
4. Three times: `update-service --cluster <c> --service <s> --force-new-deployment`, then poll `describe-services` for a PRIMARY deployment whose id differs from the previous one and is converged, and `list-service-deployments --cluster <c> --service <s>` for the record count to grow by one.
5. On AWS each round yields a new settled deployment and one more ServiceDeployment record (newest-first, distinct createdAt from `describe-service-deployments`); on the emulator the walk never progresses and is cut off at the suite's 60s per-check ceiling.
