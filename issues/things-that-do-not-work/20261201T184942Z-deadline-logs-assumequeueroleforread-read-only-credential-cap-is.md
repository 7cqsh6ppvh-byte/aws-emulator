Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: deadline__logs.queue-read-role-credentials-put-log-events-rejected deadline__logs.queue-without-role-read-credentials-rejected
Issue-Key: deadline__logs.queue-read-role-credentials-put-log-events-rejected|run#29|AssertionError|raise AssertionError("PutLogEvents with AssumeQueueRoleForRead credentials succeeded")
Issue-Key: deadline__logs.queue-without-role-read-credentials-rejected|run#16|AssertionError|assert got == expected, f"role-less queue answered {got!r}"
Issue-Commit: dd2ce936f520df30d6f460ba37dade183dd57fe5

# deadline__logs AssumeQueueRoleForRead: read-only credential cap is never enforced on PutLogEvents, and the role-less-queue refusal is worded wrong (2 causes)

> _Note: this issue was identified against the code base at commit `dd2ce936f520df30d6f460ba37dade183dd57fe5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssumeQueueRoleForRead

## Description
Two distinct root causes on the AssumeQueueRoleForRead credential path, both grounded in failing checks of the deadline__logs suite. Neither is covered by an existing open issue (the open deadline issue 20261127T092702Z-deadline-worker-scheduling-data-plane-ten-divergences-missing.md covers UpdateWorker/UpdateWorkerSchedule/BatchGetJobEntity refusals only, and the two deadline stub issues cover ListWorkers and GetTask).

Cause 1 of 4 -> Cause 1 of 2: the read-only scope of AssumeQueueRoleForRead credentials is not enforced — logs:PutLogEvents under them succeeds.
AWS: Smithy deadline#AssumeQueueRoleForRead — "Gets Amazon Web Services credentials from the queue role. The IAM permissions of the credentials are scoped down to have read-only access"; output member `credentials` (AwsCredentials) @required @sensitive; GET /2023-10-12/farms/{farmId}/queues/{queueId}/read-roles; modeled errors AccessDeniedException(403), ValidationException(400), ResourceNotFoundException(404), ThrottlingException(429), InternalServerErrorException(500). Per STS (AssumeRoleRequest$Policy) a session's permissions are the intersection of the role's identity-based policies and the session policies, so even when the queue role itself is allowed logs:PutLogEvents on the queue's log groups, a session vended by AssumeQueueRoleForRead must be refused that write. Recorded behavior: the write is refused with error code `AccessDeniedException` and the message "User: <principal> is not authorized to perform: logs:PutLogEvents on resource: <log-stream-arn> because no session policy allows the logs:PutLogEvents action". Fixed text of that message: "User: ", " is not authorized to perform: logs:PutLogEvents on resource: ", " because no session policy allows the logs:PutLogEvents action". Variable parts: <principal> is the caller ARN the vended credentials resolve to (the assumed-role session ARN of the queue role, as sts:GetCallerIdentity reports it under those credentials), and <log-stream-arn> is arn:aws:logs:<region>:<account>:log-group:<logGroupName>:log-stream:<logStreamName> built from the request's own group and stream. The status is whatever the authorization refusal carries — PutLogEvents does not model AccessDeniedException at all (Smithy logs#PutLogEvents errors: DataAlreadyAccepted/InvalidParameter/InvalidSequenceToken/ResourceNotFound/ServiceUnavailable/UnrecognizedClient) — so only the code and message are asserted here.
Emulator: the same PutLogEvents call, signed with the credentials AssumeQueueRoleForRead just vended, returns success and ingests the event (the check fails with "PutLogEvents with AssumeQueueRoleForRead credentials succeeded"). The deadline side does record a read-only cap on the minted session, but CloudWatch Logs never consults it: the PutLogEvents handler resolves the group/stream and goes straight to storage with no principal resolution and no session-policy evaluation anywhere in the body, so read-only credentials and read-write credentials are indistinguishable at that endpoint. The positive control in the same check (a direct sts:AssumeRole session of the same role writing successfully) passes, so the divergence is specifically the absence of the cap, not a broken write path.
Why: a client relying on AWS cannot trust the scoped-down credential at all. Any holder of read credentials can forge, append to, or pollute a queue's job logs; audit/least-privilege expectations around AssumeQueueRoleForRead silently hold nothing; and a policy or permission-boundary regression test that is supposed to see AccessDeniedException sees a 200 here and only fails in production.
Fix: the authorization step of the CloudWatch Logs data-plane write (the PutLogEvents handler's authorization, which must evaluate the caller's recorded session policies against logs:PutLogEvents on the target log-stream resource and refuse with the AccessDeniedException code/message above) — the deadline-side session policy that is already recorded on the minted session is the input it must read.
Traces: deadline__logs.queue-read-role-credentials-put-log-events-rejected. Code sites: services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/put_log_events.rs (handler body, lines ~400-820: no authorization of any kind); services/service-com-amazonaws-deadline-deadline/src/state/queue_role.rs lines 65-112 (`READ_ONLY_ACTION_PATTERNS`, `read_only_session_policies`, the cap that is recorded but never applied); services/service-com-amazonaws-deadline-deadline/src/ops/assume_queue_role_for_read.rs lines 179-193 (the scoped vend).

Cause 2 of 2: AssumeQueueRoleForRead on a queue with no queue role is refused with the emulator's own wording.
AWS: recorded behavior — AssumeQueueRoleForRead against a queue created without `roleArn` (the member is optional on CreateQueueRequest) is refused with ValidationException (Smithy: ValidationException, HTTP 400, "The request isn't valid...") and the message "Required parameter Queue.queueRoleArn is not provided." That message is entirely FIXED text: it names the missing request parameter and interpolates no value from the request or from state (no farm id, no queue id, no role ARN).
Emulator: the call is refused with the right code and status but the message "Queue <queueId> does not have a queue role." — the emulator's own sentence, which interpolates the queue id (recorded instance: "Queue queue-4117a1054bef3e4e82b8cbc08b2d1f8f does not have a queue role."; the id is a per-run value, the wording is the defect).
Why: a client that matches on the refusal's message — or a wrapper that surfaces AWS's parameter-named text to an operator so they know to set the queue role — does not recognize this refusal, and a test asserting AWS's sentence fails against the emulator even though the error class is right.
Fix: the message this refusal is built with in the deadline queue-role state helper that AssumeQueueRoleForRead calls when the queue carries no role.
Traces: deadline__logs.queue-without-role-read-credentials-rejected. Code site: services/service-com-amazonaws-deadline-deadline/src/state/queue_role.rs lines 248-263 (`queue_has_no_role`), reached from services/service-com-amazonaws-deadline-deadline/src/ops/assume_queue_role_for_read.rs lines 168-173.

## Evidence
Cause 1 — check deadline__logs.queue-read-role-credentials-put-log-events-rejected
Expected (AWS): PutLogEvents signed with the credentials from AssumeQueueRoleForRead is refused;
  code    = "AccessDeniedException"
  message = "User: <assumed-role session ARN of the queue role> is not authorized to perform: logs:PutLogEvents on resource: arn:aws:logs:<region>:<account>:log-group:<group>:log-stream:<stream> because no session policy allows the logs:PutLogEvents action"
  and the refused event is absent from the stream afterwards, while the same read session can still GetLogEvents.
Actual (emulator): the call SUCCEEDS. Harness output:
  File "check_deadline__logs_queue_read_role_credentials_put_log_events_rejected.py", line 200, in run
    raise AssertionError("PutLogEvents with AssumeQueueRoleForRead credentials succeeded")
  AssertionError: PutLogEvents with AssumeQueueRoleForRead credentials succeeded
Positive control in the same check (direct sts:AssumeRole session of the same queue role writes, and GetLogEvents reads the event back) passed, so the write path works and only the read-only cap is missing. services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/put_log_events.rs contains no authorization/session-policy evaluation; services/service-com-amazonaws-deadline-deadline/src/state/queue_role.rs:87-112 does record an inline read-only session policy (Allow on "*:Get*", "*:List*", "*:Describe*", ... Resource "*"), i.e. the cap exists on the session and is simply never consulted by the service serving the call.

Cause 2 — check deadline__logs.queue-without-role-read-credentials-rejected
Expected (AWS): ("ValidationException", "Required parameter Queue.queueRoleArn is not provided.")
Actual (emulator): ("ValidationException", "Queue queue-4117a1054bef3e4e82b8cbc08b2d1f8f does not have a queue role.")
Harness output:
  File "check_deadline__logs_queue_without_role_read_credentials_rejected.py", line 166, in run
    assert got == expected, f"role-less queue answered {got!r}"
  AssertionError: role-less queue answered ('ValidationException', 'Queue queue-4117a1054bef3e4e82b8cbc08b2d1f8f does not have a queue role.')
The queue id in the actual message is a per-run value; the divergence is the sentence itself (AWS names the missing parameter Queue.queueRoleArn and interpolates nothing).

## Steps to Reproduce
Cause 1 (deadline__logs.queue-read-role-credentials-put-log-events-rejected):
1. deadline:CreateFarm -> farmId.
2. iam:CreateRole with a trust policy for credentials.deadline.amazonaws.com / deadline.amazonaws.com (SourceArn = the farm ARN) plus this account's root, and an inline policy allowing logs:GetLogEvents AND logs:PutLogEvents on arn:aws:logs:<region>:<account>:log-group:/aws/deadline/<farmId>/*.
3. deadline:CreateQueue on that farm with roleArn = that role -> queueId; wait for the queue's log group /aws/deadline/<farmId>/<queueId> to exist; logs:CreateLogStream in it.
4. Positive control: sts:AssumeRole on the role directly and logs:PutLogEvents into that stream — succeeds on AWS and on the emulator.
5. deadline:AssumeQueueRoleForRead(farmId, queueId) -> credentials; sign logs:PutLogEvents into the same stream with them.
   AWS: AccessDeniedException "... because no session policy allows the logs:PutLogEvents action", and the event is not stored.
   Emulator: the call succeeds and the event is ingested.

Cause 2 (deadline__logs.queue-without-role-read-credentials-rejected):
1. deadline:CreateFarm -> farmId.
2. deadline:CreateQueue on that farm WITHOUT roleArn -> queueId (GetQueue reports no roleArn).
3. deadline:AssumeQueueRoleForRead(farmId, queueId).
   AWS: ValidationException "Required parameter Queue.queueRoleArn is not provided."
   Emulator: ValidationException "Queue <queueId> does not have a queue role."
