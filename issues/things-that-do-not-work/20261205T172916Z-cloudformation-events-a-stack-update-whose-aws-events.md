Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__events.cfn-archive-update-after-backing-record-deleted-out-of-band-rejected
Issue-Key: cloudformation__events.cfn-archive-update-after-backing-record-deleted-out-of-band-rejected|run#21|AssertionError|assert stack["StackStatus"] == "UPDATE_ROLLBACK_COMPLETE", (
Issue-Commit: 75352e5462a16772fa27393aeae25805d243c560

# cloudformation__events: a stack update whose AWS::Events::Archive update fails NotFound settles UPDATE_ROLLBACK_FAILED instead of UPDATE_ROLLBACK_COMPLETE

> _Note: this issue was identified against the code base at commit `75352e5462a16772fa27393aeae25805d243c560`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
One net-new root cause in the CloudFormation update-rollback path for EventBridge archives. The failing check is neither ALREADY FILED nor OWNED in this run: open issue 20261202T175047Z-cloudformation-events-2-causes-a-stack-declaring-aws.md lists this same check id, but against an EARLIER failure (its replay key is the CreateStack assertion `assert stack["StackStatus"] == "CREATE_COMPLETE"`). In this run the create now reaches CREATE_COMPLETE and the check advances to the update arm, where it fails on a different assertion — so that issue does not cover what is described here.

Cause 1 of 1: when a stack update makes a resource-level call that the service refuses with a not-found error, CloudFormation's rollback of that update does not complete; the stack settles UPDATE_ROLLBACK_FAILED.

AWS: a stack holds two AWS::Events::Archive resources on two different event buses, both created with RetentionDays 7. One archive is then deleted out of band with events:DeleteArchive, and the stack is updated with the same template except RetentionDays 30. The AWS::Events::Archive handler calls events:UpdateArchive for the archive whose backing record is gone; UpdateArchive answers its modeled client error for a missing archive — Smithy (eventbridge) UpdateArchive errors: ResourceNotFoundException, httpError 400 (also ConcurrentModificationException, InvalidEventPatternException, LimitExceededException, InternalException/500); ArchiveName is required, @length 1..48, @pattern ^[\.\-_A-Za-z0-9]+$ and RetentionDays @range min 0, so the request itself is well formed and only the missing record can refuse it. CloudFormation therefore: (a) records exactly one UPDATE_FAILED event for that logical resource whose ResourceStatusReason is `Resource handler returned message: "Archive <archive-name> does not exist. (Service: EventBridge, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)` — the fixed text is everything but the variable parts, which are the archive name taken from the request and the per-request Request ID, SDK attempt count and RequestToken; (b) records exactly one UPDATE_FAILED event for the untouched sibling resource with the reason `Resource update cancelled` (fixed text, no variable part); (c) rolls the whole stack back and settles the STACK at UPDATE_ROLLBACK_COMPLETE, with the failed resource settling at ResourceStatus UPDATE_COMPLETE and its PhysicalResourceId unchanged (the archive name) even though events:DescribeArchive for it still answers ResourceNotFoundException "Archive <archive-name> does not exist.", and with the sibling archive's live RetentionDays reverted to 7. Recorded behavior confirms this: the recording of this scenario reaches UPDATE_ROLLBACK_COMPLETE and then reads the reverted sibling.
Emulator: the stack settles UPDATE_ROLLBACK_FAILED — `AssertionError: updating RetentionDays on an archive with no backing record must roll back the whole stack, got 'UPDATE_ROLLBACK_FAILED'`. The rollback itself is reported as having failed, so the check never reaches the reason, resource-status and revert assertions behind it. Hypothesis: the rollback re-issues a mutating call (UpdateArchive, or a delete/recreate) against the archive whose backing record no longer exists, is refused a second time with the same not-found error, and the engine marks the rollback failed instead of settling the already-failed resource back at its previously deployed properties.
Why: a client that deploys an EventBridge archive and loses the backing record out of band is left with a stack in UPDATE_ROLLBACK_FAILED — a state AWS does not reach here. UPDATE_ROLLBACK_FAILED is not self-healing: the stack accepts no further UpdateStack, cannot be deleted normally, and requires an operator ContinueUpdateRollback (with ResourcesToSkip) to leave it. The sibling resources' properties are also left unrestored, so the recorded rollback guarantee — every untouched resource reverts to its last good value — does not hold.
Fix: the CloudFormation engine's update-rollback path for a resource whose update was refused by its provider (the failed resource must be settled back at its last deployed properties and reported UPDATE_COMPLETE with an unchanged physical id rather than re-mutated, and the stack must reach UPDATE_ROLLBACK_COMPLETE), together with the AWS::Events::Archive resource provider's update/rollback handler that issues the events:UpdateArchive call.
Traces: cloudformation__events.cfn-archive-update-after-backing-record-deleted-out-of-band-rejected.

## Evidence
Check cloudformation__events.cfn-archive-update-after-backing-record-deleted-out-of-band-rejected [mismatch]:

Error: File "check_cloudformation__events_cfn_archive_update_after_backing_record_deleted_out_of_band_rejected.py", line 106, in run
    assert stack["StackStatus"] == "UPDATE_ROLLBACK_COMPLETE", (
AssertionError: updating RetentionDays on an archive with no backing record must roll back the whole stack, got 'UPDATE_ROLLBACK_FAILED'

Expected (AWS / the recording), after DescribeStacks settles:
  StackStatus = UPDATE_ROLLBACK_COMPLETE
  exactly one Archive UPDATE_FAILED event, ResourceStatusReason =
    Resource handler returned message: "Archive <archive-name> does not exist. (Service: EventBridge, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)
  exactly one ArchiveControl UPDATE_FAILED event, ResourceStatusReason = Resource update cancelled
  DescribeStackResource(LogicalResourceId=Archive).ResourceStatus = UPDATE_COMPLETE with PhysicalResourceId = <archive-name>
  events:DescribeArchive(<archive-name>) -> ResourceNotFoundException "Archive <archive-name> does not exist."
  events:DescribeArchive(<control-name>).RetentionDays = 7 (reverted)

Actual (emulator):
  StackStatus = UPDATE_ROLLBACK_FAILED; every assertion behind the stack status is unreachable.

Variable parts above are filled from the request and state: <archive-name>/<control-name> are the names the template declares, <id>/<n>/<token> are per-request values the check masks. They are not literals of any one run.

## Steps to Reproduce
1. events:CreateEventBus twice -> bus A ARN and bus B ARN.
2. cloudformation:CreateStack with a template declaring two AWS::Events::Archive resources:
   Archive       { ArchiveName: <archive-name (<=48 chars, ^[.\-_A-Za-z0-9]+$)>, SourceArn: {"Ref": "BusArnA"}, EventPattern: {"source": ["orders"]}, RetentionDays: 7 }
   ArchiveControl{ ArchiveName: <control-name>,  SourceArn: {"Ref": "BusArnB"}, EventPattern: {"source": ["orders"]}, RetentionDays: 7 }
   with Parameters BusArnA / BusArnB set to the two bus ARNs. Poll DescribeStacks until the status is not *_IN_PROGRESS; it must be CREATE_COMPLETE.
3. events:DeleteArchive(ArchiveName=<archive-name>) — out of band, behind CloudFormation's back. events:DescribeArchive(ArchiveName=<control-name>) still reports RetentionDays 7.
4. cloudformation:UpdateStack with the SAME template and parameters except RetentionDays: 30 on both archives.
5. Poll DescribeStacks until the status is not *_IN_PROGRESS.
   Expected: UPDATE_ROLLBACK_COMPLETE; DescribeStackEvents shows one Archive UPDATE_FAILED with the NotFound handler reason above and one ArchiveControl UPDATE_FAILED with reason "Resource update cancelled"; DescribeStackResource(Archive) is UPDATE_COMPLETE with the archive name as its physical id; events:DescribeArchive(<archive-name>) is still ResourceNotFoundException; events:DescribeArchive(<control-name>).RetentionDays is back to 7.
   Emulator: UPDATE_ROLLBACK_FAILED.
