Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ssm.stack-replacement-update-cleanup-deletes-old-physical-resource cloudformation__ssm.stack-update-retain-except-on-create-deletes-new-retained-resource
Issue-Key: cloudformation__ssm.stack-replacement-update-cleanup-deletes-old-physical-resource|run#11|AssertionError|assert [r[:3] for r in rows] == [
Issue-Key: cloudformation__ssm.stack-update-retain-except-on-create-deletes-new-retained-resource|run#11|AssertionError|assert kept_rows == ["CREATE_IN_PROGRESS", "CREATE_IN_PROGRESS", "CREATE_COMPLETE",
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# Replacement and retain-except-on-create updates carry the extra "Eventual consistency check initiated" resource event

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackEvents

## Description
Cause 1 of 1: in the update paths exercised over AWS::SSM::Parameter resources, each resource's progress sequence carries one in-progress event more than AWS records, the extra one reading "Eventual consistency check initiated".

AWS: a replacing update of a resource records, for that logical id, UPDATE_IN_PROGRESS("Requested update requires the creation of a new physical resource; hence creating one."), UPDATE_IN_PROGRESS("Resource creation Initiated"), UPDATE_COMPLETE, and then, during UPDATE_COMPLETE_CLEANUP_IN_PROGRESS, DELETE_IN_PROGRESS/DELETE_COMPLETE against the OLD physical id. A resource created under an update records two CREATE_IN_PROGRESS events then CREATE_COMPLETE. Smithy: ResourceStatusReason on StackEvent is a free-form String and no text is modelled — recorded behavior only; the recordings of both checks below contain no "Eventual consistency check initiated" row.

Emulator: inserts an additional in-progress event with the fixed reason text "Eventual consistency check initiated" (variable parts — logical id, physical id — taken from the stack's state) after "Resource creation Initiated" in both the replacing-update sequence and the create sequence of the retained resource.

Why: a client that asserts on the replacement event sequence (the documented order a replacement is observable by) or counts in-progress events to decide whether a resource was retried sees an event AWS never emits, so replacement/cleanup detection built on the event stream mis-reads the update.

Fix: the CloudFormation stack-event recorder used by the update/replacement and cleanup paths (same component as the create path; see the cloudformation issue filed for the create/change-set/rollback paths in this same sweep).

Traces: cloudformation__ssm.stack-replacement-update-cleanup-deletes-old-physical-resource; cloudformation__ssm.stack-update-retain-except-on-create-deletes-new-retained-resource.

## Evidence
stack-replacement-update-cleanup-deletes-old-physical-resource — events of the replacing update: [(stack,'UPDATE_IN_PROGRESS','User Initiated'), ('Param','UPDATE_IN_PROGRESS','Requested update requires the creation of a new physical resource; hence creating one.'), ('Param','UPDATE_IN_PROGRESS','Resource creation Initiated'), ('Param','UPDATE_IN_PROGRESS','Eventual consistency check initiated'), ('Param','UPDATE_COMPLETE',None), (stack,'UPDATE_COMPLETE_CLEANUP_IN_PROGRESS',None), ('Param','DELETE_IN_PROGRESS',None), ('Param','DELETE_COMPLETE',None), (stack,'UPDATE_COMPLETE',None)] — the fourth row is the divergence.

stack-update-retain-except-on-create-deletes-new-retained-resource — AssertionError: Kept with the flag: ['CREATE_IN_PROGRESS','CREATE_IN_PROGRESS','CREATE_IN_PROGRESS','CREATE_COMPLETE','DELETE_IN_PROGRESS','DELETE_COMPLETE']; expected two CREATE_IN_PROGRESS rows, not three.

## Steps to Reproduce
1. CreateStack with an AWS::SSM::Parameter carrying an explicit Name.
2. UpdateStack changing Name so the parameter must be replaced; wait for UPDATE_COMPLETE.
3. DescribeStackEvents and list (LogicalResourceId, ResourceStatus, ResourceStatusReason): an extra ('Param','UPDATE_IN_PROGRESS','Eventual consistency check initiated') row appears between "Resource creation Initiated" and UPDATE_COMPLETE.
4. Repeat with a resource added under an update with DeletionPolicy/UpdateReplacePolicy RetainExceptOnCreate: its create sequence shows three CREATE_IN_PROGRESS rows.
