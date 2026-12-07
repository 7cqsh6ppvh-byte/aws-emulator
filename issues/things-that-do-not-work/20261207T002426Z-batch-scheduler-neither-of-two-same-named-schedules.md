Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy
Issue-Key: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy|run#26|AssertionError|raise AssertionError(f"the policy carries tags {seen!r}; both schedules never fired")
Issue-Commit: 5261d09e1d737efe5518168778f9b6b033056fd2

# batch__scheduler: neither of two same-named schedules in different groups ever invokes its universal aws-sdk:batch:tagResource target, so the Batch scheduling policy is never tagged (regression of the group-keying fix)

> _Note: this issue was identified against the code base at commit `5261d09e1d737efe5518168778f9b6b033056fd2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
One net-new cause in EventBridge Scheduler's occurrence-dispatch component. This check is NOT covered by any open issue: the open sibling 20261206T105849Z-iam-mq-scheduler-after-the-now-correctly-refused.md carries the iam__mq__scheduler replay key and concerns an mq:createTags occurrence, and 20261206T102929Z-scheduler-sqs-a-one-time-schedule-whose-target.md concerns an SQS (not universal) target. The two resolved issues that previously claimed this ground — 20261127T123834Z-batch-scheduler-a-universal-aws-sdk-batch-tagresource.md ("a universal aws-sdk:batch:tagResource target never calls Batch, so the scheduling policy is never tagged") and 20261202T202713Z-batch-scheduler-a-schedule-whose-name-duplicates-an.md ("a schedule whose name duplicates an existing schedule in another group is accepted but never fires") — are both marked fixed, and a resolved issue never covers a failure. The observable state is now WORSE than the one the latter recorded: at the time that issue was written the first group's occurrence DID fire and did tag the policy under its own ARN (which is how that issue could prove the universal-target path worked); in this replay NO occurrence fires at all.

Cause 1 of 1: an ENABLED one-time schedule whose Target.Arn is the universal form arn:aws:scheduler:::aws-sdk:batch:tagResource is accepted and read back faithfully, but its occurrence never issues the Batch TagResource call — for either of the two schedules in the scenario. Failing check: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy

AWS: Smithy (services/service-com-amazonaws-scheduler-awschronosservice) models CreateSchedule as POST /schedules/{Name} with Name a required @httpLabel (@length min 1 / max 64, @pattern ^[0-9a-zA-Z-_.]+$), GroupName optional with the same length/pattern, ScheduleExpression/Target/FlexibleTimeWindow required, and the required output ScheduleArn carrying @pattern ^arn:aws[a-z-]*:scheduler:[a-z0-9\-]+:\d{12}:schedule\/[0-9a-zA-Z-_.]+\/[0-9a-zA-Z-_.]+$ — the ARN is group-qualified, so a schedule's identity is the pair (GroupName, Name) and one Name may exist once per group; ConflictException (409) is modeled for re-using a Name inside ONE group only. Modeled errors: ValidationException 400, ResourceNotFoundException 404, ConflictException 409, ServiceQuotaExceededException 402, ThrottlingException 429, InternalServerException 500. The model does not describe occurrence dispatch, so that part is AWS's universal-target documentation (https://docs.aws.amazon.com/scheduler/latest/UserGuide/managing-targets-universal.html) plus recorded behavior: at the instant named by ScheduleExpression at(<instant>) on an ENABLED schedule with FlexibleTimeWindow {Mode: OFF}, Scheduler assumes Target.RoleArn and performs exactly one call of the <service>:<action> named by arn:<partition>:scheduler:::aws-sdk:<service>:<action> with Target.Input as the request body, substituting the reserved template <aws.scheduler.schedule-arn> with that schedule's OWN group-qualified ARN. Recorded behavior for this scenario: both one-time occurrences fire and each calls batch:TagResource, so Batch ListTagsForResource on the scheduling policy reports one tag per schedule whose value is that schedule's own ARN.

Emulator: every control-plane leg is correct — Batch CreateSchedulingPolicy, the IAM role trusted by scheduler.amazonaws.com with Allow batch:TagResource on the policy ARN, both CreateScheduleGroup calls, CreateSchedule of the 64-character name in group A (200), the 65-character name refused 400 ValidationException with the message whose fixed head is "1 validation error detected: Value '" and fixed tail "' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64" (variable part = the submitted name), the duplicate name inside group A refused 409 ConflictException with fixed head "Schedule " and fixed tail " already exists." (variable part = the submitted name), ListSchedules(GroupName=<group-a>, NamePrefix=<stem>) returning exactly the one legal name, and CreateSchedule of the same name in group B (200, with its own group-qualified ScheduleArn). Then NOTHING fires: Batch ListTagsForResource(<policy-arn>), polled until the check's budget expires, reports only the static tag written at policy creation — neither occurrence's tag key is present. No ValidationException, no dead-letter record and no failed-invocation signal accompanies the missing invocations; both schedules remain present and ENABLED on GetSchedule.

Observation caveat, stated plainly: the check schedules at(now+40s) and then polls with a budget clamped to the harness's remaining time, so the firm observation is that neither universal-target invocation happened inside the observed window — not that an occurrence fired and dropped the call. What makes this a divergence rather than a budget artifact is that under the same check the group-A occurrence previously DID appear within the same budget (recorded in 20261202T202713Z), and it no longer does. A fixer should re-replay the check id and, to separate a missing invocation from a lead-time-bound observation, re-run the same wiring with a lead time well inside the per-check cap.

Why: a client that organises schedules into groups and re-uses one stable schedule name per group (the documented pattern, since a Name is scoped to its group) gets 200 and a valid group-qualified ARN for every group, and GetSchedule/ListSchedules keep reporting every schedule as present and ENABLED, yet none of the scheduled mutating SDK work (tagging, rotation, start/stop — anything wired onto the universal target) ever happens. The failure is completely silent: no refusal at create time, no error on read, nothing dead-lettered, so there is no signal to alert on and no way to test the guarantee that a schedule, once accepted, runs. Any behavioral check whose final assertion is an occurrence's side effect on a universal target is also unable to reach a verdict.

Fix: the occurrence-scheduling/dispatch component of the scheduler crate — the registry of pending occurrences built from stored schedules must key every schedule by its full (GroupName, Name) identity, as the schedule store and the ARN already do, and at the occurrence instant must assume Target.RoleArn and perform the <service>:<action> named by a Target.Arn of the form arn:aws:scheduler:::aws-sdk:<service>:<action> (here batch:TagResource) with Target.Input as the request body and <aws.scheduler.schedule-arn> resolved to that schedule's own ARN, recording the invocation so a failure surfaces through Target.DeadLetterConfig/RetryPolicy rather than silently. The CreateSchedule-side name-length, conflict and listing behavior it sits behind is correct and must not be changed.

Traces: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy (see trace_ids).

## Evidence
Check: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy
Verdict reported by the suite: [mismatch]
  File "check_batch__scheduler_schedule_name_over_64_chars_rejected_while_64_char_name_tags_batch_policy.py", line 212, in run
    raise AssertionError(f"the policy carries tags {seen!r}; both schedules never fired")
  AssertionError: the policy carries tags {'sim2real': 'schedule-name-rule'}; both schedules never fired

Setup performed by the check:
  batch.CreateSchedulingPolicy(name=<pol>, tags={"sim2real": "schedule-name-rule"}) -> <policy-arn>
  iam.CreateRole(trust: Allow sts:AssumeRole to Principal {Service: "scheduler.amazonaws.com"}, Condition StringEquals aws:SourceAccount = <account>)
  iam.PutRolePolicy(Allow batch:TagResource on <policy-arn>) -> <role-arn>
  scheduler.CreateScheduleGroup(Name=<group-a>) and CreateScheduleGroup(Name=<group-b>)
  one 64-character name <name> matching ^[0-9a-zA-Z-_.]+$
  Target for each schedule: {Arn: "arn:aws:scheduler:::aws-sdk:batch:tagResource", RoleArn: <role-arn>,
     Input: {"ResourceArn": "<policy-arn>", "Tags": {"fired-a"|"fired-b": "<aws.scheduler.schedule-arn>"}},
     RetryPolicy: {MaximumRetryAttempts: 3, MaximumEventAgeInSeconds: 300}}
  ScheduleExpression at(<now+40s>), ScheduleExpressionTimezone UTC, FlexibleTimeWindow {Mode: OFF}, State ENABLED

Legs the emulator gets right (they must keep passing):
  CreateSchedule(Name=<name>, GroupName=<group-a>)        -> 200, ScheduleArn ...:schedule/<group-a>/<name>
  GetSchedule(Name=<name>, GroupName=<group-a>)           -> Name == <name>, GroupName == <group-a>
  CreateSchedule(Name=<name>+"q", GroupName=<group-a>)    -> 400 ValidationException, message = fixed head
      "1 validation error detected: Value '" + <the submitted 65-char name> + fixed tail
      "' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64"
  CreateSchedule(Name=<name>, GroupName=<group-a>) again  -> 409 ConflictException, message = fixed head
      "Schedule " + <name> + fixed tail " already exists."
  ListSchedules(GroupName=<group-a>, NamePrefix=<stem>)   -> exactly {<name>}
  CreateSchedule(Name=<name>, GroupName=<group-b>)        -> 200, ScheduleArn ...:schedule/<group-b>/<name>

FAILING leg:
  loop: batch.ListTagsForResource(resourceArn=<policy-arn>) until both keys appear
  Expected (AWS): tags contain BOTH
      "fired-a" = arn:aws:scheduler:<region>:<account>:schedule/<group-a>/<name>
      "fired-b" = arn:aws:scheduler:<region>:<account>:schedule/<group-b>/<name>
    (each value is the firing schedule's OWN group-qualified ARN, from the <aws.scheduler.schedule-arn> substitution)
  Actual (emulator): tags contain only
      "sim2real" = "schedule-name-rule"   (the static tag set at policy creation)
    Neither "fired-a" nor "fired-b" is ever written, and no refusal or dead-letter record accompanies this.

Regression relative to the resolved issue 20261202T202713Z-batch-scheduler-a-schedule-whose-name-duplicates-an.md, which recorded for this same check:
      got only  "fired-a" = ...:schedule/<group-a>/<name>  and  "sim2real" = "schedule-name-rule"
  i.e. group A's occurrence then fired. It no longer does, so now no occurrence fires at all.

Requirement vs per-run values: the HTTP 200s, the 400 ValidationException code and its message template, the 409 ConflictException code and its message template, the existence of ONE batch:TagResource invocation per stored (GroupName, Name) schedule at its due instant, the identity Target.Input -> request body, and the resolution of <aws.scheduler.schedule-arn> to the firing schedule's own group-qualified ARN are the requirements. The generated policy name and ARN, role name, group names, the generated 64-character schedule name, the region, the account id, the tag keys and the fire instant are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from that checkout; replay the behavioral suite (simparity-behavioral-aws-v1) and observe check batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy end as [mismatch] with "the policy carries tags {'sim2real': 'schedule-name-rule'}; both schedules never fired".
2. batch.CreateSchedulingPolicy(name=<any>, tags={"sim2real": "schedule-name-rule"}); note <policy-arn>.
3. iam.CreateRole with a trust policy allowing sts:AssumeRole to Principal {Service: "scheduler.amazonaws.com"} (Condition StringEquals aws:SourceAccount = <account>), then iam.PutRolePolicy allowing batch:TagResource on <policy-arn>; note <role-arn>.
4. scheduler.CreateScheduleGroup(Name=<group-a>) and scheduler.CreateScheduleGroup(Name=<group-b>).
5. Pick one 64-character name <name> matching ^[0-9a-zA-Z-_.]+$.
6. scheduler.CreateSchedule(Name=<name>, GroupName=<group-a>, ScheduleExpression="at(<now+20s>)" (use a lead time well inside the per-check cap when reproducing), ScheduleExpressionTimezone="UTC", FlexibleTimeWindow={Mode: OFF}, State="ENABLED", Target={Arn: "arn:aws:scheduler:::aws-sdk:batch:tagResource", RoleArn: <role-arn>, Input: '{"ResourceArn":"<policy-arn>","Tags":{"fired-a":"<aws.scheduler.schedule-arn>"}}', RetryPolicy: {MaximumRetryAttempts: 3, MaximumEventAgeInSeconds: 300}}) -> expect 200 with ScheduleArn ...:schedule/<group-a>/<name>.
7. scheduler.GetSchedule(Name=<name>, GroupName=<group-a>) -> expect Name/GroupName echoed (this already behaves).
8. scheduler.CreateSchedule with Name=<name>+"q" in <group-a> -> expect 400 ValidationException "1 validation error detected: Value '<that name>' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64" (this already behaves).
9. scheduler.CreateSchedule with Name=<name> in <group-a> again -> expect 409 ConflictException "Schedule <name> already exists." (this already behaves).
10. scheduler.CreateSchedule with the SAME <name> but GroupName=<group-b> and tag key "fired-b" -> expect 200 with ScheduleArn ...:schedule/<group-b>/<name>.
11. After both fire instants, poll batch.ListTagsForResource(resourceArn=<policy-arn>).
    Expect BOTH "fired-a" = arn:aws:scheduler:<region>:<account>:schedule/<group-a>/<name> and "fired-b" = arn:aws:scheduler:<region>:<account>:schedule/<group-b>/<name>.
    Observe only the static "sim2real" tag: neither universal aws-sdk:batch:tagResource occurrence is ever invoked, while GetSchedule in both groups still reports the schedules present and ENABLED and nothing is refused or dead-lettered.
