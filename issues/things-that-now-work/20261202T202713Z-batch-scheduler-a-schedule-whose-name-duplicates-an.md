Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy
Issue-Key: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy|run#26|AssertionError|raise AssertionError(f"the policy carries tags {seen!r}; both schedules never fired")
Issue-Commit: ca56c14300ba61f3326d62e26a46cfd43dcc8e27

# batch__scheduler: a schedule whose name duplicates an existing schedule in another group is accepted but never fires

> _Note: this issue was identified against the code base at commit `ca56c14300ba61f3326d62e26a46cfd43dcc8e27`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSchedule

## Description
One net-new cause in EventBridge Scheduler's occurrence dispatch.

Cause 1 of 1: two schedules that share a Name but live in different schedule groups are two independent schedules, and the emulator only ever fires the first of them.

AWS: a schedule's identity is the pair (GroupName, Name), and Name is unique only within its group. Smithy (com-amazonaws-scheduler-awschronosservice): CreateSchedule.Name is a required @httpLabel on POST /schedules/{Name} with @length min 1 / max 64 and @pattern ^[0-9a-zA-Z-_.]+$; GroupName is @length min 1 / max 64 with the same pattern; the required output member ScheduleArn carries @pattern ^arn:aws[a-z-]*:scheduler:[a-z0-9\-]+:\d{12}:schedule\/[0-9a-zA-Z-_.]+\/[0-9a-zA-Z-_.]+$ — i.e. the ARN is group-qualified, so the same Name under two groups yields two distinct ARNs and two distinct resources. ConflictException (409) is modeled for a re-used Name *inside one group* only. Consequently each of the two same-named schedules fires on its own schedule expression, and in each invocation the reserved template <aws.scheduler.schedule-arn> resolves to that schedule's OWN group-qualified ARN. Recorded behavior for this check: both one-time at() occurrences fire and each calls the universal target arn:<partition>:scheduler:::aws-sdk:batch:tagResource, so the Batch scheduling policy ends up carrying one tag per schedule whose value is that schedule's own ARN.

Emulator: the second CreateSchedule — identical 64-character Name, second group — is accepted with HTTP 200 and returns its own group-qualified ScheduleArn (…:schedule/<group-b>/<name>), but that schedule never fires. After polling Batch ListTagsForResource on the scheduling policy for 240 s, the policy carries only the tag written by the FIRST group's occurrence, whose value is …:schedule/<group-a>/<name>, plus the static tag set at policy creation; the second schedule's tag key is never written. Every neighbouring leg of the same check passed, which narrows the defect: a 65-character Name was refused with ValidationException "1 validation error detected: Value '<name>' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64"; the duplicate Name inside group A was refused with ConflictException "Schedule <name> already exists."; ListSchedules in group A with the shared NamePrefix listed exactly the one name; and the universal aws-sdk:batch:tagResource delivery path demonstrably works, because group A's occurrence did fire and did tag the policy under the correct ARN. So creation, validation and delivery are all fine — only the second, same-named schedule is never dispatched.

Hypothesis: the pending-occurrence registry / timer map in the scheduler crate is keyed on the schedule Name alone rather than on (GroupName, Name), so inserting the second schedule either collides with the first entry and is dropped (insert-if-absent) or is masked by it; the schedule store itself is correctly keyed per group, which is why GetSchedule, ListSchedules and the ConflictException all still answer correctly.

Why: a client that organises schedules into groups and re-uses a stable schedule name per group (the documented pattern — a name is scoped to its group) gets a 200 and a valid ARN for every group, but only one group's schedule ever runs. The failure is completely silent: no refusal at create time, no error on GetSchedule, no dead-letter event, and ListSchedules in the second group still shows the schedule as present and ENABLED. Work scheduled per tenant/per environment group simply never happens, and the client has no signal to detect it.

Fix: the occurrence-scheduling/dispatch component of the scheduler crate — the registry of pending occurrences built from stored schedules must be keyed by the full (GroupName, Name) identity, as the schedule store and the ARN already are, so that every stored schedule gets its own timer and its own invocation with its own <aws.scheduler.schedule-arn> substitution.

Traces: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy

## Evidence
Check: batch__scheduler.schedule-name-over-64-chars-rejected-while-64-char-name-tags-batch-policy

Setup: a Batch scheduling policy tagged {"sim2real": "schedule-name-rule"}; an execution role trusted by scheduler.amazonaws.com and allowed only batch:TagResource on that policy; two schedule groups <group-a> and <group-b>; one 64-character schedule name <name> matching ^[0-9a-zA-Z-_.]+$.

Both schedules use ScheduleExpression at(<now+40s>), FlexibleTimeWindow Mode=OFF, State=ENABLED and Target.Arn = arn:aws:scheduler:::aws-sdk:batch:tagResource with Input {"ResourceArn": <policy-arn>, "Tags": {"fired-a"|"fired-b": "<aws.scheduler.schedule-arn>"}}.

CreateSchedule(Name=<name>, GroupName=<group-a>)  -> 200, ScheduleArn …:schedule/<group-a>/<name>   (correct)
CreateSchedule(Name=<name>+"q", GroupName=<group-a>) -> 400 ValidationException, message with fixed head "1 validation error detected: Value '" and fixed tail "' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64" (correct)
CreateSchedule(Name=<name>, GroupName=<group-a>) again -> 409 ConflictException "Schedule <name> already exists." (correct)
ListSchedules(GroupName=<group-a>, NamePrefix=<stem>) -> exactly {<name>} (correct)
CreateSchedule(Name=<name>, GroupName=<group-b>) -> 200, ScheduleArn …:schedule/<group-b>/<name>  (accepted)

Then Batch ListTagsForResource(<policy-arn>) polled for 240 s:
  expected tags to contain BOTH
    "fired-a" = arn:aws:scheduler:<region>:<account>:schedule/<group-a>/<name>
    "fired-b" = arn:aws:scheduler:<region>:<account>:schedule/<group-b>/<name>
  got only
    "fired-a" = arn:aws:scheduler:<region>:<account>:schedule/<group-a>/<name>
    "sim2real" = "schedule-name-rule"   (the static tag from policy creation)
  i.e. the key written by <group-b>'s occurrence is absent after the full budget.

Harness assertion: AssertionError: the policy carries tags {'fired-a': 'arn:aws:scheduler:<region>:<account>:schedule/<group-a>/<name>', 'sim2real': 'schedule-name-rule'}; both schedules never fired

(The group-a ARN value proves the universal aws-sdk:batch:tagResource target and the <aws.scheduler.schedule-arn> substitution both work; only the second same-named schedule is never dispatched. Group names, the generated schedule name, region/account and timestamps are per-run values, not part of the requirement.)

## Steps to Reproduce
1. Boot the emulator.
2. Batch: CreateSchedulingPolicy(name=<pol>, tags={"sim2real": "schedule-name-rule"}) and note <policy-arn>.
3. IAM: create a role trusted by scheduler.amazonaws.com (Condition StringEquals aws:SourceAccount = <account>) and PutRolePolicy allowing batch:TagResource on <policy-arn>. Note <role-arn>.
4. Scheduler: CreateScheduleGroup(Name=<group-a>) and CreateScheduleGroup(Name=<group-b>).
5. Pick one 64-character name <name> matching ^[0-9a-zA-Z-_.]+$.
6. CreateSchedule(Name=<name>, GroupName=<group-a>, ScheduleExpression=at(<now+40s>), ScheduleExpressionTimezone=UTC, FlexibleTimeWindow={Mode: OFF}, State=ENABLED, Target={Arn: "arn:aws:scheduler:::aws-sdk:batch:tagResource", RoleArn: <role-arn>, Input: {"ResourceArn": "<policy-arn>", "Tags": {"fired-a": "<aws.scheduler.schedule-arn>"}}, RetryPolicy: {MaximumRetryAttempts: 3, MaximumEventAgeInSeconds: 300}}). Expect 200.
7. CreateSchedule with the SAME <name> but GroupName=<group-b> and tag key "fired-b". Expect 200 with ScheduleArn …:schedule/<group-b>/<name>.
8. Poll Batch ListTagsForResource(resourceArn=<policy-arn>) for up to 240 s.
   Expect BOTH "fired-a" = …:schedule/<group-a>/<name> and "fired-b" = …:schedule/<group-b>/<name>.
   Observe only "fired-a" (plus the static "sim2real" tag): the group-b schedule never fires, while GetSchedule(Name=<name>, GroupName=<group-b>) still reports it present and ENABLED.
