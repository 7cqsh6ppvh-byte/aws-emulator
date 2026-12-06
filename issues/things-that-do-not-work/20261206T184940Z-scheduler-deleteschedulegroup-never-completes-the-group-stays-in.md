Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: scheduler.deploy-cfn-schedule-group-with-nested-schedule
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler.deploy-cfn-schedule-group-with-nested-schedule|run#22|AssertionError|raise AssertionError(f"schedule group {group_name} still exists after stack deletion")
Issue-Commit: 39ed016b9cf91768400fbcf6cbc4ef24570428dc

# scheduler: DeleteScheduleGroup never completes — the group stays in State=DELETING forever and GetScheduleGroup keeps returning 200 instead of ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `39ed016b9cf91768400fbcf6cbc4ef24570428dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteScheduleGroup

## Description
Cause 1 of 1: a deleted schedule group is never actually removed from EventBridge Scheduler state; it is only flipped to the transient DELETING state and left there, so every subsequent read of that group still succeeds.

AWS: Smithy (services/service-com-amazonaws-scheduler-awschronosservice/smithy-model/com-amazonaws-scheduler-awschronosservice.json) models DeleteScheduleGroup as DELETE /schedule-groups/{Name} (idempotent, empty output) and GetScheduleGroup as GET /schedule-groups/{Name} with error ResourceNotFoundException (errorKind client, httpError 404, doc: "The request references a resource which does not exist."). ScheduleGroupState is the two-value enum [ACTIVE, DELETING] — DELETING is a transient state the deletion passes through, not a resting state. After the delete completes, AWS answers GetScheduleGroup for that name with HTTP 404, Code ResourceNotFoundException and Message "Schedule group <Name> does not exist."; the fixed text is "Schedule group " ... " does not exist." and the only variable part is <Name>, the group name taken verbatim from the request. The same ResourceNotFoundException with the group-level message is what GetSchedule returns for a schedule addressed inside a group that no longer exists, and the group's name becomes reusable again. Deletion of a group also deletes the schedules it contains.

Emulator: the group is marked State=DELETING and never removed. A CloudFormation stack holding an AWS::Scheduler::ScheduleGroup reaches DELETE_COMPLETE (so CFN reports the resource deleted), yet GetScheduleGroup(Name=<group>) then answers HTTP 200 with a full body — Arn, Name, CreationDate, a bumped LastModificationDate and State='DELETING' — instead of 404 ResourceNotFoundException. The state never advances past DELETING, so this is permanent rather than a race: the check polls the stack to a terminal DELETE_COMPLETE before reading.

Why: a client cannot tell deletion from a stuck deletion. Delete-then-recreate and teardown/retry loops that wait for ResourceNotFoundException never terminate; code that treats a successful GetScheduleGroup as "exists" sees a phantom group forever, name reuse after delete appears to conflict, and cleanup assertions (the standard way CloudFormation/IaC tests prove a stack removed what it made) pass against AWS and fail here. Anything addressing a schedule inside the group also keeps getting 200 instead of the modeled 404.

Fix: the DeleteScheduleGroup handler and the scheduler service's schedule-group state — the delete must remove the group record (and the schedules nested in it) rather than only writing State=DELETING, and GetScheduleGroup/GetSchedule lookups must miss a removed group and raise ResourceNotFoundException (404) with the message above. If a DELETING phase is modeled at all it must be transient and terminate in removal.

Traces: behavioral check scheduler.deploy-cfn-schedule-group-with-nested-schedule — after the CFN stack reaches DELETE_COMPLETE, GetScheduleGroup still succeeds ("schedule group <name> still exists after stack deletion"), where the check expects ResourceNotFoundException with Message "Schedule group <name> does not exist."

## Evidence
Check scheduler.deploy-cfn-schedule-group-with-nested-schedule:

Expected (AWS): after the stack holding the AWS::Scheduler::ScheduleGroup reaches DELETE_COMPLETE, scheduler.get_schedule_group(Name=<group>) -> HTTP 404, Error.Code 'ResourceNotFoundException', Error.Message 'Schedule group <group> does not exist.' (fixed text "Schedule group " / " does not exist."; <group> is the Name from the request). scheduler.get_schedule(Name=<schedule>, GroupName=<group>) -> the same 404 ResourceNotFoundException with the group-level message.

Actual (emulator): get_schedule_group succeeds, so the check raises
  AssertionError: schedule group sim2real-sched-grp-d7c01449f88c still exists after stack deletion
(at check_scheduler_deploy_cfn_schedule_group_with_nested_schedule.py line 132, after cfn stack_delete_complete waiter returned). The group is still served with State='DELETING' rather than being gone.

## Steps to Reproduce
1. CreateStack with a template containing AWS::Scheduler::ScheduleGroup (Name=<group>), an AWS::SQS::Queue, an AWS::IAM::Role trusting scheduler.amazonaws.com, and an AWS::Scheduler::Schedule (GroupName=<group>, ScheduleExpression 'rate(1 day)', State DISABLED, FlexibleTimeWindow Mode OFF, SQS target). Wait for CREATE_COMPLETE.
2. Confirm ListScheduleGroups(NamePrefix=<group>) shows the group ACTIVE and ListSchedules(GroupName=<group>) shows the nested schedule.
3. DeleteStack and wait for DELETE_COMPLETE.
4. Call GetScheduleGroup(Name=<group>). AWS: 404 ResourceNotFoundException 'Schedule group <group> does not exist.' Emulator: HTTP 200 with State='DELETING'.
5. Call GetSchedule(Name=<schedule>, GroupName=<group>): AWS returns the same 404; the emulator still resolves the group. Re-polling step 4 shows State stays 'DELETING' indefinitely.
