Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target
Issue-Key: iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target|run#21|Timeout|time.sleep(2)
Issue-Commit: d77066f62316dd461ed9fb5b230b90e1394b0ba4

# iam__mq__scheduler: after the (now correctly) refused UpdateSchedule the surviving mq:createTags schedule never invokes its universal aws-sdk target, so the check reaches no verdict at the 60 s harness cap

> _Note: this issue was identified against the code base at commit `d77066f62316dd461ed9fb5b230b90e1394b0ba4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateSchedule

## Description
Cause 1 of 1: EventBridge Scheduler's occurrence dispatch for a universal (`arn:aws:scheduler:::aws-sdk:<service>:<action>`) target never issues the targeted AWS SDK call, so a schedule that survives a refused UpdateSchedule is stored and read back faithfully but never actually runs. The check that exercises this (iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target) no longer fails on the refusal leg — it now runs past the ValidationException assertions and the unchanged-target assertions and dies waiting for the kept `mq:createTags` occurrence to tag the configuration, reaching no graded verdict inside the 60 s per-check cap.
Failing check: iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target

AWS: Smithy (services/service-com-amazonaws-scheduler-awschronosservice) models UpdateSchedule as PUT /schedules/{Name} with required Name (@length 1..64, @pattern ^[0-9a-zA-Z-_.]+$), ScheduleExpression, Target and FlexibleTimeWindow, output ScheduleArn, and the modeled errors ValidationException (client, httpError 400), ResourceNotFoundException (404), ConflictException (409), ServiceQuotaExceededException (402), ThrottlingException (429), InternalServerException (500). The model does not describe occurrence dispatch, so for that part this is recorded behavior plus AWS's universal-target documentation (https://docs.aws.amazon.com/scheduler/latest/UserGuide/managing-targets-universal.html): a universal target may invoke a MUTATING AWS SDK action, and Scheduler, at the instant named by `ScheduleExpression at(<instant>)` with `FlexibleTimeWindow {Mode: OFF}` on an ENABLED schedule, assumes `Target.RoleArn` and performs exactly one call of that action with the request body given verbatim by `Target.Input`. Recorded behavior for this scenario: (a) UpdateSchedule re-pointing a working `aws-sdk:mq:createTags` schedule at the read-only `aws-sdk:mq:listConfigurations` is refused 400 ValidationException with the message `Invalid RequestJson provided. Reason listConfigurations API is not supported.` — fixed text `Invalid RequestJson provided. Reason ` + ` API is not supported.`, variable part = the action segment of the request's Target.Arn in that service's own camelCase spelling; (b) BECAUSE the update was refused the stored schedule is byte-for-byte unchanged (Target.Arn still `...aws-sdk:mq:createTags`, Target.Input still the original `{"ResourceArn": <cfg arn>, "Tags": {"scheduled-marker": <marker>}}`, ScheduleExpression unchanged); and (c) when that unchanged schedule comes due it still calls mq:CreateTags, so mq ListTags on the configuration ARN subsequently reports the schedule's tag key with the value the schedule's Input carried. Legs (a) and (b) are the subject of the already-fixed issue 20261127T094848Z-iam-mq-scheduler-scheduler-accepts-a-universal-target-naming-a-read.md; leg (c), which that same issue also stated as a requirement ("and it must still fire its original target when due"), is what is still unmet — this is NOT a refusal regression, the refusal itself now behaves.

Emulator: everything up to the firing is accepted — mq CreateConfiguration, iam CreateRole/PutRolePolicy, scheduler CreateSchedule on the `aws-sdk:mq:createTags` target, GetSchedule, and the UpdateSchedule refusal with the unchanged read-back. The check then polls mq ListTags(ResourceArn=<cfg arn>) for the marker tag the occurrence must write and the marker never appears; the check is killed by the harness with `Check timed out after 60.0s` (verdict: mismatch) instead of completing. No ValidationException, no dead-letter delivery and no failed-invocation signal accompanies the missing invocation — the schedule simply never does anything. Two sibling dispatch gaps are already open and point the same way without covering this check or carrying its replay key: 20261206T102929Z-scheduler-sqs-a-one-time-schedule-whose-target.md (templated SQS target never delivers) and 20261203T221001Z-iam-sagemaker-scheduler-sts-the-minimum-privilege-sagemaker--r2.md (templated SageMaker target never issues its call); neither concerns the universal `aws-sdk:` target, and 20261202T202713Z-batch-scheduler-a-schedule-whose-name-duplicates-an.md is about occurrence keying on Name alone.

Observation caveat, stated plainly: this check schedules at(now+75s) and then waits up to 200 s for the tag, while the harness cap is 60 s, so the firm observation is that the universal-target invocation did not happen inside the observed window and the check can reach no verdict at all under the cap — not that the occurrence fired and dropped the call. A fixer should re-replay the check id and, if the universal-target dispatcher is in fact present, re-run the same wiring with a lead time well inside the 60 s cap to separate a missing invocation from a lead-time-bound observation.

Why: a client wires scheduled maintenance (tagging, rotation, start/stop, any mutating SDK action) onto Scheduler's universal target and verifies the negative path — a bad UpdateSchedule must be refused AND must leave the working schedule running. Against the emulator the refusal and the read-back both look right, so the client concludes its schedule is intact, yet the scheduled work never happens: no tag is written, no error is raised, nothing is dead-lettered, so there is nothing to alert on and no way to test the "the schedule survived and still runs" guarantee that is the whole point of the refusal. Every behavioral check whose final assertion is an occurrence's side effect on a universal target is also unable to finish.

Fix: the occurrence-dispatch component of the scheduler crate — at the occurrence instant, for a Target.Arn of the form `arn:aws:scheduler:::aws-sdk:<service>:<action>`, assume Target.RoleArn and perform that service's `<action>` with Target.Input as the request body (here mq:CreateTags with ResourceArn/Tags), recording the invocation so a failure surfaces through Target.DeadLetterConfig/RetryPolicy rather than silently. The CreateSchedule/UpdateSchedule-side universal-target validation it sits behind now behaves correctly and must not be changed.

Traces: iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target (see trace_ids).

## Evidence
Check: iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target
Verdict reported by the suite: [mismatch] — `Error: Check timed out after 60.0s` (no assertion was reached; the previous run of this check failed at `_refused(...)` with `AssertionError: the call was expected to be refused but returned {...}`, which no longer happens).

Setup performed by the check:
  mq.CreateConfiguration(EngineType="ACTIVEMQ", Name=<unique>, Tags={"sim2real":"true"}) -> Id/Arn
  iam.CreateRole(AssumeRolePolicyDocument allowing sts:AssumeRole to Principal {Service: "scheduler.amazonaws.com"}) + iam.PutRolePolicy(Allow mq:CreateTags on that configuration ARN)
  scheduler.CreateSchedule(Name=<unique>, ScheduleExpression="at(<now+75s>)", ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={"Mode":"OFF"},
      Target={Arn: "arn:aws:scheduler:::aws-sdk:mq:createTags", RoleArn: <role>, Input: '{"ResourceArn": "<cfg arn>", "Tags": {"scheduled-marker": "<marker>"}}'}) -> 200
  scheduler.GetSchedule(Name=<same>) -> the pre-update snapshot

Legs the emulator now gets right (they must keep passing):
  scheduler.UpdateSchedule(Name=<same>, Target={Arn: "arn:aws:scheduler:::aws-sdk:mq:listConfigurations", RoleArn: <role>, Input: '{"MaxResults": 5}'}, same expression/window)
    -> 400 ValidationException, Message "Invalid RequestJson provided. Reason listConfigurations API is not supported."
  scheduler.GetSchedule(Name=<same>) -> Target.Arn == "arn:aws:scheduler:::aws-sdk:mq:createTags", Target.Input == the original ResourceArn/Tags body, ScheduleExpression == the pre-update value

FAILING leg:
  loop: mq.ListTags(ResourceArn=<cfg arn>) until Tags["scheduled-marker"] == <marker>, budget 200 s
  Expected (AWS): the surviving schedule's occurrence calls mq:CreateTags with the Input verbatim, so ListTags reports the marker key with the Input's value.
  Actual (emulator): ListTags never reports the key; the check is killed by the harness -> "Check timed out after 60.0s". The check's own failure text, had it been allowed to run out its budget, is
    AssertionError: the schedule kept after the refused update never ran mq:createTags within 200s; configuration tags are {...}

Requirement vs per-run values: the HTTP 400, the error code ValidationException and the message template (fixed text "Invalid RequestJson provided. Reason " + " API is not supported.", variable = the action segment of the request's Target.Arn) are requirements, as are the existence of the mq:CreateTags invocation at the due instant and the identity Input -> request body. The configuration id/ARN, role name, schedule name, marker value, region, account id and the fire instant are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from that checkout; replay the behavioral suite (simparity-behavioral-aws-v1) and observe check iam__mq__scheduler.update-schedule-to-read-only-mq-target-rejected-keeps-original-target end as "Check timed out after 60.0s".
2. mq.CreateConfiguration(EngineType="ACTIVEMQ", Name=<any>) and keep the returned Id and Arn.
3. iam.CreateRole with a trust policy allowing sts:AssumeRole to Principal {Service: "scheduler.amazonaws.com"}; iam.PutRolePolicy with Allow mq:CreateTags on that configuration ARN.
4. scheduler.CreateSchedule(Name=<new>, ScheduleExpression="at(<now+20s>)" (use a lead time well inside the 60 s per-check cap when reproducing), ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={"Mode":"OFF"}, Target={Arn:"arn:aws:scheduler:::aws-sdk:mq:createTags", RoleArn:<role arn>, Input:'{"ResourceArn":"<cfg arn>","Tags":{"scheduled-marker":"<marker>"}}'}) -> expect 200.
5. scheduler.GetSchedule(Name=<same>) and record Target.Arn, Target.Input and ScheduleExpression.
6. scheduler.UpdateSchedule(Name=<same>, Target={Arn:"arn:aws:scheduler:::aws-sdk:mq:listConfigurations", RoleArn:<role arn>, Input:'{"MaxResults":5}'}, same expression/window) -> expect 400 ValidationException "Invalid RequestJson provided. Reason listConfigurations API is not supported." (this already behaves).
7. scheduler.GetSchedule(Name=<same>) again and confirm the three recorded fields are unchanged (this already behaves).
8. After the fire instant, poll mq.ListTags(ResourceArn=<cfg arn>).
   Expect: Tags contains "scheduled-marker" with the value from the schedule's Input, because the surviving schedule invoked mq:CreateTags.
   Observe: the tag never appears — the universal aws-sdk target is never invoked, and nothing is refused or dead-lettered to indicate it.
