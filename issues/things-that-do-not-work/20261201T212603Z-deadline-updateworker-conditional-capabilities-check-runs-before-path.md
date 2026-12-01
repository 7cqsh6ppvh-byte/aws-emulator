Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: deadline.delete-worker-before-stopped-rejected deadline.update-worker-refuses-a-worker-addressed-through-another-fleet-rejected
Issue-Shape-Id: com.amazonaws.deadline#Deadline
Issue-Key: deadline.delete-worker-before-stopped-rejected|run#28|AssertionError|assert mutate_error.get("Code") == "ResourceNotFoundException", f"expected ResourceNotFoundException, got {mutate_error}"
Issue-Key: deadline.update-worker-refuses-a-worker-addressed-through-another-fleet-rejected|run#14|AssertionError|assert (log.get("logDriver"), log.get("options")) == (
Issue-Commit: ab5bf05a1e67185d6e6fb5dcd8b3f8760e7a3159

# deadline UpdateWorker: conditional capabilities check runs before path resolution (404 served as 400), and the response never carries the worker's awslogs log configuration (2 causes)

> _Note: this issue was identified against the code base at commit `ab5bf05a1e67185d6e6fb5dcd8b3f8760e7a3159`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateWorker

## Description
Two distinct root causes in the deadline UpdateWorker handler (services/service-com-amazonaws-deadline-deadline/src/ops/update_worker.rs). Both must be closed before submitting.

Cause 1 of 2: the conditionally-required `capabilities` check is evaluated BEFORE the farm/fleet/worker path is resolved, so a call against a worker that does not exist is refused as a validation error instead of a not-found error.
AWS: Smithy model `UpdateWorker` (PATCH /2023-10-12/farms/{farmId}/fleets/{fleetId}/workers/{workerId}) declares farmId, fleetId and workerId as @required @httpLabel members and `capabilities` (WorkerCapabilities) as OPTIONAL; it models ResourceNotFoundException (HTTP 404, members message/resourceId/resourceType @required) and ValidationException (HTTP 400). Recorded behavior: real AWS resolves the addressed worker first — UpdateWorker on a deleted/foreign worker id answers HTTP 404 ResourceNotFoundException with message `Resource of type worker with id <workerId> does not exist.` (fixed text `Resource of type worker with id ` + the workerId from the request + `.`), with resourceType=`worker` and resourceId=<workerId>, regardless of whether the request carried `capabilities`. The conditional "a STARTED report must advertise capabilities" rule applies only once the worker has been resolved.
Emulator: lines 181-188 return ValidationException (HTTP 400) `{'Code': 'ValidationException', 'Message': 'Required parameter capabilities is missing from the request'}` before the farm lookup at line 193 and the worker lookup at line 212, so a deleted worker id + status=STARTED without capabilities is answered 400 ValidationException rather than 404 ResourceNotFoundException.
Why: a worker agent or control-plane client cannot tell "this worker is gone, stop reporting / re-register" from "my request was malformed". Not-found is the signal cleanup and re-registration logic branches on (botocore `ResourceNotFoundException`), and teardown helpers that treat ResourceNotFoundException as "already deleted" instead raise, so flows that delete a worker and then observe the dead id diverge and the 404-only members resourceType/resourceId are never emitted.
Fix: in the UpdateWorker handler, move the conditional `capabilities`-for-STARTED refusal (and any other request-body-conditional refusal) to AFTER the farm → fleet → worker resolution, so path resolution 404s take precedence over conditional 400s; the three resolution branches already produce the correct ResourceNotFoundException.
Traces: check `deadline.delete-worker-before-stopped-rejected` — after the worker is deleted, `update_worker(farmId, fleetId, workerId, status='STARTED')` on the dead id asserted ResourceNotFoundException and got ValidationException.

Cause 2 of 2: UpdateWorker's response omits the `log` member entirely, so a worker that successfully reports STARTED is told nothing about where to write its session logs.
AWS: Smithy `UpdateWorkerResponse` has members `log` (LogConfiguration — "The worker log to update") and `hostConfiguration`; LogConfiguration has @required `logDriver` plus `options`, `parameters` and `error`. Recorded behavior: on a successful transition to STARTED, real AWS returns `log` with logDriver=`awslogs` and options `{"logGroupName": "/aws/deadline/<farmId>/<fleetId>", "logStreamName": "<workerId>"}` — the fixed parts are the driver name `awslogs`, the option keys `logGroupName`/`logStreamName` and the group-name template `/aws/deadline/<farmId>/<fleetId>`; the farmId, fleetId and workerId are the values from the request. No `error` member is present when the configuration resolved. The matching CloudWatch Logs group is the one Deadline Cloud creates under the `/aws/deadline/<farmId>/` prefix.
Emulator: line 259-266 hard-codes `log: None`, so the response body carries only `hostConfiguration` and the client sees `log == {}`.
Why: the worker agent takes its log destination from this response; with no `log` it has no log driver, no log group and no log stream, so nothing an agent would write is addressable and a client that reads `log['logDriver']`/`log['options']` gets a KeyError or an empty mapping. It also makes a genuinely failed log setup (which AWS reports via LogConfiguration.error) indistinguishable from success.
Fix: in the UpdateWorker handler's response construction (and the same member on GetWorker, which is populated from the same place), build the LogConfiguration from the resolved farm/fleet/worker: logDriver `awslogs`, options logGroupName `/aws/deadline/<farmId>/<fleetId>` and logStreamName <workerId>, leaving `error` unset; the fleet/worker state is where that group/stream naming belongs.
Traces: check `deadline.update-worker-refuses-a-worker-addressed-through-another-fleet-rejected` — the misaddressed-update refusal passed, then the successful `update_worker(status='STARTED')` through the worker's own fleet asserted the log destination and failed with `the started worker's log goes to the wrong place: {}`.

Neither cause is covered by an open issue: the open deadline issues are scaffold stubs (20261127T092702Z-deadline-listworkers-stub.md, 20261128T013912Z-deadline-gettask-stub.md) and 20261201T184942Z-deadline-logs-assumequeueroleforread-read-only-credential-cap-is.md, which concern AssumeQueueRoleForRead/PutLogEvents, not UpdateWorker.

## Evidence
Cause 1 — check deadline.delete-worker-before-stopped-rejected:
  expected: UpdateWorker on a deleted workerId -> HTTP 404 ResourceNotFoundException, Message 'Resource of type worker with id <workerId> does not exist.', resourceType='worker', resourceId=<workerId>
  actual:   HTTP 400 {'Code': 'ValidationException', 'Message': 'Required parameter capabilities is missing from the request'}
  assertion: AssertionError: expected ResourceNotFoundException, got {'Message': 'Required parameter capabilities is missing from the request', 'Code': 'ValidationException'}
  cause in code: services/.../src/ops/update_worker.rs lines 181-188 (capabilities-for-STARTED refusal) execute before the farm/fleet/worker lookups at lines 193, 200 and 212.

Cause 2 — check deadline.update-worker-refuses-a-worker-addressed-through-another-fleet-rejected:
  expected: UpdateWorker(status='STARTED', capabilities=...) -> response log = {'logDriver': 'awslogs', 'options': {'logGroupName': '/aws/deadline/<farmId>/<fleetId>', 'logStreamName': '<workerId>'}} with no 'error' member
  actual:   response carries no 'log' member at all; client reads log == {}
  assertion: AssertionError: the started worker's log goes to the wrong place: {}
  cause in code: services/.../src/ops/update_worker.rs line 264 returns `log: None` unconditionally.

## Steps to Reproduce
Cause 1:
1. CreateFarm; CreateFleet (customerManaged, NO_SCALING, LINUX/x86_64, maxWorkerCount=2) and wait for ACTIVE.
2. CreateWorker in that fleet; UpdateWorker status=STARTED with capabilities to start it; UpdateWorker status=STOPPED; DeleteWorker.
3. Call UpdateWorker(farmId, fleetId, workerId=<the deleted worker>, status='STARTED') with NO capabilities.
4. Observe HTTP 400 ValidationException 'Required parameter capabilities is missing from the request'; AWS answers HTTP 404 ResourceNotFoundException 'Resource of type worker with id <workerId> does not exist.' with resourceType/resourceId set.

Cause 2:
1. CreateFarm; create two ACTIVE customer-managed fleets in it; CreateWorker in the first fleet.
2. Call UpdateWorker(farmId, fleetId=<the worker's own fleet>, workerId, status='STARTED', capabilities={amounts: amount.worker.vcpu/amount.worker.memory, attributes: attr.worker.os.family/attr.worker.cpu.arch}).
3. Inspect the response: no 'log' member. AWS returns log.logDriver='awslogs' and log.options={'logGroupName': '/aws/deadline/<farmId>/<fleetId>', 'logStreamName': '<workerId>'}.
