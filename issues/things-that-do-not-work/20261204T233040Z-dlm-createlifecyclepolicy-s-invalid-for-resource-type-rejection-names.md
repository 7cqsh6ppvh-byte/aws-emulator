Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dlm.create-policy-variable-tags-without-instance-resource-type-rejected
Issue-Shape-Id: com.amazonaws.dlm#dlm_20180112
Issue-Key: dlm.create-policy-variable-tags-without-instance-resource-type-rejected|run#7|AssertionError|assert err.get("Message") == (
Issue-Commit: 9b08f69024dfadbf9c6058287083a5649c76903c

# CreateLifecyclePolicy's "invalid for Resource Type" rejection names an internal JSON path with a 1-based index instead of the bare member name AWS reports

> _Note: this issue was identified against the code base at commit `9b08f69024dfadbf9c6058287083a5649c76903c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLifecyclePolicy

## Description
Cause 1 of 1: the InvalidRequestException message DLM raises when a schedule member is not admitted by the policy's ResourceTypes is built from the emulator's internal traversal path rather than from the member name AWS names, and the schedule index it embeds is 1-based.

AWS: Schedule.VariableTags is documented '[AMI policies and snapshot policies that target instances only] ... Variable tags are only valid for EBS Snapshot Management – Instance policies.' (Smithy: dlm Schedule$VariableTags documentation), so CreateLifecyclePolicy with PolicyDetails.ResourceTypes=[VOLUME] and a Schedules[].VariableTags entry is refused. Recorded behavior: HTTP 400, Error.Code `InvalidRequestException`, Error.Message `The following parameter(s) are invalid for Resource Type {VOLUME}: VariableTags`. In that message the fixed text is `The following parameter(s) are invalid for Resource Type {` ... `}: ` followed by a comma-separated list; the variable parts are the requested resource type(s) inside the braces (taken from PolicyDetails.ResourceTypes) and the offending parameter names, which AWS reports as the BARE modeled member name (`VariableTags`) — no `PolicyDetails.`/`Schedules[i].` prefix and no index.

Emulator: the code and status match, but the message is `The following parameter(s) are invalid for Resource Type {VOLUME}: PolicyDetails.Schedules[1].VariableTags` — the member name is replaced by a fully-qualified internal path, and the schedule index is 1-based (the entry is the first and only schedule, i.e. index 0 in the request's Schedules list).

Why: a client that matches or displays this rejection sees a parameter name AWS never emits. Assertions and error-mapping keyed on the AWS message fail, and the 1-based index actively misdirects a caller to a schedule that is not the offending one (or does not exist) when a policy has several schedules.

Fix: the message construction in CreateLifecyclePolicy's PolicyDetails/resource-type admission validation — report the offending modeled member name only, and if an index is ever emitted it must be the request's 0-based list position.

Traces: dlm.create-policy-variable-tags-without-instance-resource-type-rejected.

## Evidence
Check dlm.create-policy-variable-tags-without-instance-resource-type-rejected, assertion at check_dlm_create_policy_variable_tags_without_instance_resource_type_rejected.py:34.

Request: CreateLifecyclePolicy with ExecutionRoleArn=<dlm service role>, State=ENABLED, PolicyDetails={PolicyType: EBS_SNAPSHOT_MANAGEMENT, ResourceTypes: ["VOLUME"], TargetTags: [{Key: <target>, Value: variable-tags-check}], Schedules: [{Name: sim2real-sched, CreateRule: {Interval: 24, IntervalUnit: HOURS, Times: ["03:00"]}, RetainRule: {Count: 1}, VariableTags: [{Key: sim2real-dlm-vt, Value: "$(instance-id)"}]}]}.

Expected (AWS): Code=InvalidRequestException, Message='The following parameter(s) are invalid for Resource Type {VOLUME}: VariableTags'
Actual (emulator): Code=InvalidRequestException (matches), Message='The following parameter(s) are invalid for Resource Type {VOLUME}: PolicyDetails.Schedules[1].VariableTags'

Differences: (a) parameter named as internal path 'PolicyDetails.Schedules[1].VariableTags' instead of bare 'VariableTags'; (b) index 1 for the request's first (0th) schedule.

The check's positive control (identical VariableTags accepted and read back for ResourceTypes=[INSTANCE]) was not reached because the assertion fires first.

## Steps to Reproduce
1. iam.create_role with a trust policy for dlm.amazonaws.com and attach arn:aws:iam::aws:policy/service-role/AWSDataLifecycleManagerServiceRole.
2. dlm.create_lifecycle_policy(ExecutionRoleArn=<that role arn>, Description=<any>, State='ENABLED', PolicyDetails={'PolicyType':'EBS_SNAPSHOT_MANAGEMENT','ResourceTypes':['VOLUME'],'TargetTags':[{'Key':'t','Value':'v'}],'Schedules':[{'Name':'sim2real-sched','CreateRule':{'Interval':24,'IntervalUnit':'HOURS','Times':['03:00']},'RetainRule':{'Count':1},'VariableTags':[{'Key':'k','Value':'$(instance-id)'}]}]}).
3. Catch the ClientError and read response['Error']['Message'].
4. Observe the internal path with a 1-based index instead of the bare member name 'VariableTags'.
