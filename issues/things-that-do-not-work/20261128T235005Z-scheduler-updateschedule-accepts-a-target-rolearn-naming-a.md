Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler.scheduler-update-target-role-to-an-unassumable-role-rejected
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler.scheduler-update-target-role-to-an-unassumable-role-rejected|_error#10|AssertionError|raise AssertionError("the call was expected to fail but succeeded")
Issue-Commit: 3e834a6050126412197530155145f72631600c57

# scheduler: UpdateSchedule accepts a Target.RoleArn naming a role Scheduler cannot assume, mutating a working schedule instead of refusing with ValidationException

> _Note: this issue was identified against the code base at commit `3e834a6050126412197530155145f72631600c57`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateSchedule

## Description
One net-new cause in EventBridge Scheduler's UpdateSchedule execution-role handling, found on the UPDATE path of an already-delivering schedule. Related open issue 20261127T123834Z-scheduler-five-missing-or-over-strict-target-validations.md describes the same class of defect under its Cause 2, but it carries only the CreateSchedule replay key (scheduler.create-schedule-target-role-arn-length-bounds-rejected) and does not carry this check, so this failure is not covered by it.

Cause 1 of 1: UpdateSchedule accepts a syntactically valid Target.RoleArn that names no role EventBridge Scheduler can assume.
AWS: Scheduler resolves the execution role and verifies it can assume it on every mutating call, UpdateSchedule included, BEFORE persisting the new configuration. A RoleArn that passes field validation but names a role that does not exist (or whose trust policy does not allow scheduler.amazonaws.com) is refused with HTTP 400, error code ValidationException and the message "The execution role you provide must allow AWS EventBridge Scheduler to assume the role." — that sentence is entirely fixed text, with no variable part taken from the request or state. Smithy: scheduler#UpdateSchedule declares ValidationException (httpError 400) among its errors, and scheduler#RoleArn is @length min 1 max 1600 with @pattern ^arn:aws[a-z-]*:iam::\d{12}:role\/[\w+=,.@\/-]+$ — i.e. the pattern only proves the ARN is well formed, so a well-formed ARN for an absent role reaches the assume check. Because the call is refused, the stored Target.RoleArn is unchanged (GetSchedule still returns the original role) and the schedule keeps delivering its original Input to its original target on every subsequent occurrence.
Emulator: returns 200 for the same UpdateSchedule, i.e. it never resolves the role nor runs the assume check; the request was expected to be refused but succeeded. The schedule's stored Target.RoleArn is therefore replaced with the unassumable one.
Why: a client that mistypes or stale-copies an execution role ARN on an update gets a success response and a silently broken schedule — the error is never reported at configure time, where AWS reports it, and the previously working delivery configuration has already been overwritten. Code that relies on the refusal being atomic (retry the update, keep serving with the old role) instead loses the working role, so a typo turns a live schedule into one that can never deliver. Any client assertion that an accepted UpdateSchedule means an assumable role is wrong against this emulator.
Fix: the UpdateSchedule handler's execution-role resolution in the scheduler crate — resolve Target.RoleArn against IAM and run the scheduler.amazonaws.com assume check before the new configuration is written to state, so the refusal happens with no mutation (same check the CreateSchedule path needs, per the related issue's Cause 2).
Traces: scheduler.scheduler-update-target-role-to-an-unassumable-role-rejected

## Evidence
Cause 1 — scheduler.scheduler-update-target-role-to-an-unassumable-role-rejected:
  Setup (all accepted): an SQS queue, an IAM role trusted by scheduler.amazonaws.com and granting sqs:SendMessage on that queue, and CreateSchedule(ScheduleExpression="rate(1 minute)", FlexibleTimeWindow={Mode: OFF}, State=ENABLED, Target={Arn: <queue ARN>, RoleArn: <that role>, Input: {"marker": <marker>}}). The check first proves the schedule actually delivers that payload to the queue, so the later refusal cannot be IAM propagation.
  Call: UpdateSchedule(Name=<schedule>, ScheduleExpression="rate(1 minute)", ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={Mode: OFF}, State=ENABLED, Target={Arn: <queue ARN>, Input: <unchanged>, RoleArn: "arn:aws:iam::<account>:role/<name of a role that does not exist>"}) — exactly one thing changed.
  expected HTTP 400 ValidationException with Message "The execution role you provide must allow AWS EventBridge Scheduler to assume the role." (fixed text, no request- or state-derived parts), GetSchedule still returning Target.RoleArn == <the original role ARN>, and the schedule still delivering {"marker": <marker>} on the next occurrence.
  got      HTTP 200 (UpdateSchedule succeeded): AssertionError "the call was expected to fail but succeeded" raised at check_scheduler_scheduler_update_target_role_to_an_unassumable_role_rejected.py line 126 from the _error() helper wrapping the update_schedule call at line 68. No ValidationException of any code was produced, so the error code and message are both absent rather than wrong.

## Steps to Reproduce
1. Boot the emulator.
2. sqs:CreateQueue, then GetQueueAttributes to read QueueArn.
3. iam:CreateRole with a trust policy allowing sts:AssumeRole for Principal Service scheduler.amazonaws.com, then PutRolePolicy allowing sqs:SendMessage on that queue ARN.
4. scheduler:CreateSchedule(Name=<n>, ScheduleExpression="rate(1 minute)", ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={"Mode":"OFF"}, State="ENABLED", Target={"Arn":<queue ARN>,"RoleArn":<role ARN>,"Input":"{\"marker\":\"m1\"}"}) and wait until a message carrying marker m1 arrives on the queue (proves the schedule works).
5. scheduler:UpdateSchedule with the same parameters but Target.RoleArn = "arn:aws:iam::<account>:role/does-not-exist-<random>" (well formed, matches scheduler#RoleArn's pattern, names no role).
6. Expect HTTP 400 ValidationException "The execution role you provide must allow AWS EventBridge Scheduler to assume the role."; observe HTTP 200.
7. scheduler:GetSchedule(Name=<n>) — expect Target.RoleArn to be the ORIGINAL role ARN; observe the unassumable ARN was stored.
