Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler.update-schedule-target-role-deleted-succeeds
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler|UpdateSchedule|ValidationException
Issue-Commit: 1e0649cd47ac9035d84256e4185b8742232adf04

# scheduler: UpdateSchedule re-runs the execution-role assume check and refuses a re-submitted, unchanged dangling Target.RoleArn with ValidationException instead of accepting the update

> _Note: this issue was identified against the code base at commit `1e0649cd47ac9035d84256e4185b8742232adf04`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateSchedule

## Description
One net-new cause in EventBridge Scheduler's UpdateSchedule execution-role handling, on the path where the schedule's ALREADY-STORED Target.RoleArn has since been deleted and is re-submitted unchanged.

Note the related open issue 20261128T235005Z-scheduler-updateschedule-accepts-a-target-rolearn-naming-a.md (and Cause 2 of 20261127T123834Z-scheduler-five-missing-or-over-strict-target-validations.md), which describe the opposite polarity on a DIFFERENT input: there the RoleArn is CHANGED to a role that never existed, and the emulator wrongly accepts it. Neither issue carries this check's replay key, and neither covers it: this failure is the emulator being over-strict on the unchanged-RoleArn update path, not under-strict on the changed-RoleArn path. A fixer must not satisfy one by breaking the other — the two inputs must get different verdicts.

Cause 1 of 1: UpdateSchedule refuses an update whose Target.RoleArn is byte-identical to the one already stored on the schedule, merely because that role has since been deleted.
AWS: recorded behavior only for the assume-check scoping — the Smithy model does not model role resolution at all. Smithy: scheduler#UpdateSchedule is PUT /schedules/{Name} and declares ValidationException (errorKind client, httpError 400) among ConflictException/InternalServerException/ResourceNotFoundException/ServiceQuotaExceededException/ThrottlingException; Target and FlexibleTimeWindow and ScheduleExpression are @required; nothing in the model states that Target.RoleArn must resolve to an existing or assumable role, so that rule is behavioral, not modeled. What the recording shows: after DeleteRole on the schedule's execution role (independently confirmed gone — iam:GetRole answers NoSuchEntity with the message "The role with name <RoleName> cannot be found.", whose only variable part is the role name from the request), and after CreateSchedule has been observed to refuse that same deleted role with ValidationException (so the role is provably past IAM propagation and provably unassumable), UpdateSchedule on the existing schedule carrying that same dangling RoleArn returns HTTP 200 and the mutation APPLIES: a subsequent GetSchedule returns the new Description, State ENABLED, and Target.RoleArn still the dangling ARN. The schedule is left fully ordinary and further-updatable — repointing Target.RoleArn at a freshly created, assumable role also succeeds. Hypothesis: AWS scopes the assume check to a RoleArn that is new to the resource (create, or an update that changes it), so re-submitting the stored value is not re-validated; assumability is then enforced only at invocation time.
Emulator: the same UpdateSchedule is refused with error code 'ValidationException' (HTTP 400). The check asserted success and raised "expected UpdateSchedule to succeed despite a deleted target role, got 'ValidationException'" at check_scheduler_update_schedule_target_role_deleted_succeeds.py line 71. Because the call is refused, none of the requested changes apply: Description stays "original-desc" and State stays DISABLED instead of becoming "updated-desc-with-dangling-role"/ENABLED.
Why: a client cannot modify ANY field of a schedule whose execution role was deleted out from under it — not the Description, not the State, and critically not Target.RoleArn itself, because UpdateSchedule is a full-replacement PUT that requires Target and so must carry a RoleArn. On AWS the repair path is exactly this call (update the schedule, pointing it at a live role, or disable it); on the emulator the schedule is wedged: the only operation that can fix it is refused for the very reason it needs fixing. Read-modify-write clients that fetch a schedule and write it back unchanged-except-one-field also break, since the fetched RoleArn may be dangling. Any client treating a 400 ValidationException here as "my request was malformed" misdiagnoses a server-side state condition.
Fix: the UpdateSchedule handler's execution-role resolution / assume check in the scheduler crate — scope it to a Target.RoleArn that DIFFERS from the value currently persisted for that schedule, and skip it when the submitted RoleArn equals the stored one, so a dangling-but-unchanged role does not block the update. Leave the CreateSchedule path and the changed-RoleArn update path validating as the related issues require.
Traces: scheduler.update-schedule-target-role-deleted-succeeds

## Evidence
Cause 1 — scheduler.update-schedule-target-role-deleted-succeeds:
  Setup (all accepted): sqs:CreateQueue + GetQueueAttributes for QueueArn; iam:CreateRole with a trust policy allowing sts:AssumeRole for Principal Service scheduler.amazonaws.com, plus PutRolePolicy allowing sqs:SendMessage on that queue; scheduler:CreateSchedule(Name=<n>, Description="original-desc", ScheduleExpression="rate(2 minutes)", FlexibleTimeWindow={"Mode":"OFF"}, State="DISABLED", Target={"Arn":<queue ARN>,"RoleArn":<role ARN>}).
  Premises the check proves before the call under test, so the expected success cannot rest on a still-live role:
    - the role's inline policies are deleted and iam:DeleteRole is called;
    - iam:GetRole(RoleName=<role>) answers NoSuchEntity with Message "The role with name <role> cannot be found." — asserted and PASSED, so the role is really gone;
    - a throwaway scheduler:CreateSchedule carrying that same RoleArn is polled until it is refused with ValidationException — it was refused, so the emulator provably considers the role unassumable at this point.
  Call under test: scheduler:UpdateSchedule(Name=<n>, Description="updated-desc-with-dangling-role", ScheduleExpression="rate(2 minutes)", FlexibleTimeWindow={"Mode":"OFF"}, State="ENABLED", Target={"Arn":<queue ARN>,"RoleArn":<the deleted role ARN, unchanged from what is stored>}).
  expected HTTP 200, then GetSchedule(Name=<n>) returning Description == "updated-desc-with-dangling-role", State == "ENABLED", and Target.RoleArn == the dangling ARN (unchanged); then a further UpdateSchedule repointing Target.RoleArn at a newly created assumable role also returning 200 with GetSchedule showing Description == "updated-desc-2" and the new RoleArn.
  got      HTTP 400 with Error.Code 'ValidationException'. AssertionError "expected UpdateSchedule to succeed despite a deleted target role, got 'ValidationException'" raised at check_scheduler_update_schedule_target_role_deleted_succeeds.py line 71, from the ClientError handler wrapping the update_schedule call at line 8592 of the replay listing. The run stops there, so the post-update GetSchedule assertions and the repoint-to-a-live-role assertions were never reached; the schedule's stored Description/State remain the original "original-desc"/DISABLED.
  Note on message fidelity: because the call should not be refused at all, there is no AWS-side error code or message to compare against here — the divergence is the refusal itself (status 400 and code ValidationException where 200 is required), not the wording of a message.

## Steps to Reproduce
1. Boot the emulator.
2. sqs:CreateQueue(QueueName=<q>), then sqs:GetQueueAttributes(QueueUrl=<url>, AttributeNames=["QueueArn"]) to read <queue ARN>.
3. iam:CreateRole(RoleName=<r>, AssumeRolePolicyDocument={"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"scheduler.amazonaws.com"},"Action":"sts:AssumeRole"}]}), then iam:PutRolePolicy allowing sqs:SendMessage on <queue ARN>. Note <role ARN>.
4. scheduler:CreateSchedule(Name=<n>, Description="original-desc", ScheduleExpression="rate(2 minutes)", FlexibleTimeWindow={"Mode":"OFF"}, State="DISABLED", Target={"Arn":<queue ARN>,"RoleArn":<role ARN>}).
5. iam:DeleteRolePolicy for each inline policy of <r>, then iam:DeleteRole(RoleName=<r>).
6. iam:GetRole(RoleName=<r>) — confirm NoSuchEntity / "The role with name <r> cannot be found."
7. Optional, to confirm the role is now treated as unassumable: scheduler:CreateSchedule of a throwaway DISABLED schedule with Target.RoleArn=<role ARN> — it is refused with ValidationException.
8. scheduler:UpdateSchedule(Name=<n>, Description="updated-desc-with-dangling-role", ScheduleExpression="rate(2 minutes)", FlexibleTimeWindow={"Mode":"OFF"}, State="ENABLED", Target={"Arn":<queue ARN>,"RoleArn":<role ARN>}) — the RoleArn is identical to the one already stored.
9. Expect HTTP 200; observe HTTP 400 ValidationException.
10. scheduler:GetSchedule(Name=<n>) — expect Description "updated-desc-with-dangling-role", State "ENABLED", Target.RoleArn the dangling ARN; observe the original "original-desc"/DISABLED because the update was refused.
11. scheduler:UpdateSchedule again with Target.RoleArn set to a freshly created assumable role and Description "updated-desc-2" — expect 200 and GetSchedule reflecting both, confirming the schedule is not wedged.
