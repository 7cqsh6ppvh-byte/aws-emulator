Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__scheduler.deploy-scheduler-schedule-and-group-round-trip-and-delete
Issue-Key: cloudformation__scheduler.deploy-scheduler-schedule-and-group-round-trip-and-delete|expect_error#33|AssertionError|raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
Issue-Commit: 39ed016b9cf91768400fbcf6cbc4ef24570428dc

# cloudformation__scheduler: deleting a stack's AWS::Scheduler::ScheduleGroup leaves the group resting in State=DELETING, so GetScheduleGroup returns 200 after DELETE_COMPLETE instead of ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `39ed016b9cf91768400fbcf6cbc4ef24570428dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteScheduleGroup

## Description
Cause 1 of 1: the delete of an AWS::Scheduler::ScheduleGroup backing a CloudFormation stack resource never removes the group — it is parked in the transient DELETING state — so the stack reports DELETE_COMPLETE while Scheduler still serves the group.

AWS: Smithy (services/service-com-amazonaws-scheduler-awschronosservice/smithy-model/com-amazonaws-scheduler-awschronosservice.json) models DeleteScheduleGroup as DELETE /schedule-groups/{Name}, idempotent, empty output; GetScheduleGroup is GET /schedule-groups/{Name} with modeled error ResourceNotFoundException (errorKind client, httpError 404, doc "The request references a resource which does not exist."). ScheduleGroupState is the enum [ACTIVE, DELETING]; DELETING is a state the deletion passes through, after which the group no longer exists. Once CloudFormation reports the ScheduleGroup resource deleted (stack DELETE_COMPLETE), GetScheduleGroup for that name answers HTTP 404, Code ResourceNotFoundException, Message "Schedule group <Name> does not exist." — fixed text "Schedule group " ... " does not exist.", with <Name> the group name from the request. A schedule that lived in that group likewise reads back as ResourceNotFoundException (for a schedule in the default group the message names the schedule: "Schedule <Name> does not exist.").

Emulator: after DeleteStack drives the stack to DELETE_COMPLETE, GetScheduleGroup(Name=<group>) returns HTTP 200 with the whole group body — Arn, Name, CreationDate, an updated LastModificationDate and State='DELETING' — rather than the modeled 404 ResourceNotFoundException. The group is only flagged DELETING and never reaped, so it stays readable permanently; the stack's own status says the resource is gone.

Why: a client gets a CloudFormation stack that claims to have deleted its resources while the underlying Scheduler group is still live and addressable. Teardown and redeploy flows that wait for ResourceNotFoundException (or that recreate the same group name after a stack delete) never converge, drift detection and cleanup verification read the phantom group as existing, and the DELETING state is interpreted as an in-progress deletion that never finishes. Resources leak across stacks.

Fix: the DeleteScheduleGroup handler and the scheduler service's schedule-group state (the path CloudFormation's AWS::Scheduler::ScheduleGroup delete invokes) — the group record and the schedules nested in it must be removed, not merely flipped to State=DELETING, and GetScheduleGroup/GetSchedule must then raise ResourceNotFoundException with HTTP 404 and the messages above. A modeled DELETING phase must be transient and end in removal before the stack resource is reported deleted.

Traces: behavioral check cloudformation__scheduler.deploy-scheduler-schedule-and-group-round-trip-and-delete — the stack round-trips correctly but the post-delete GetScheduleGroup succeeds with State='DELETING' where ResourceNotFoundException is expected.

## Evidence
Check cloudformation__scheduler.deploy-scheduler-schedule-and-group-round-trip-and-delete (line 289 of the check, after delete_stack() returned DELETE_COMPLETE):

Expected (AWS): GetScheduleGroup(Name=<group>) -> HTTP 404, Error.Code 'ResourceNotFoundException', Error.Message 'Schedule group <group> does not exist.'; GetSchedule(Name=<schedule>) -> HTTP 404 'ResourceNotFoundException', Message 'Schedule <schedule> does not exist.'

Actual (emulator):
  AssertionError: expected ResourceNotFoundException but the call succeeded: {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'Arn': 'arn:aws:scheduler:<region>:<account>:schedule-group/<group>', 'CreationDate': <ts>, 'LastModificationDate': <ts>, 'Name': '<group>', 'State': 'DELETING'}

(The recorded run's host/region/account, generated group name and timestamps are per-run values; the requirement is the 404/ResourceNotFoundException and its message template, and that State never rests at 'DELETING'.)

## Steps to Reproduce
1. CreateStack (Capabilities=['CAPABILITY_NAMED_IAM']) with a template holding an AWS::Scheduler::ScheduleGroup (Name=<group>), an AWS::SQS::Queue, an AWS::IAM::Role for scheduler.amazonaws.com and an AWS::Scheduler::Schedule in the default group targeting the queue. Wait for CREATE_COMPLETE.
2. Verify ListScheduleGroups/GetScheduleGroup report the group with State 'ACTIVE' and GetSchedule reads back the templated properties.
3. DeleteStack by StackId and poll DescribeStacks until DELETE_COMPLETE.
4. Call GetScheduleGroup(Name=<group>). AWS: HTTP 404 ResourceNotFoundException, Message 'Schedule group <group> does not exist.' Emulator: HTTP 200 with State='DELETING'.
5. Call GetSchedule(Name=<schedule>). AWS: HTTP 404 ResourceNotFoundException, Message 'Schedule <schedule> does not exist.'
6. Repeat step 4 after any delay: State remains 'DELETING' and the group is never removed.
