Issue-Source: trace-sweep-divergence
Issue-Trace: assessment-run-and-replication-config-unknown-arns
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: assessment-run-and-replication-config-unknown-arns assessment-run-unknown-task-rejected
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms|DescribeReplicationTaskAssessmentRuns|4xx->2xx|$.__type
Issue-Key: dms|DescribeReplicationTaskAssessmentRuns|4xx->2xx|$.message
Issue-Key: dms|DescribeReplicationTaskAssessmentRuns|4xx->2xx|status
Issue-Key: dms|StartReplicationTaskAssessmentRun|4xx->4xx|$.__type
Issue-Key: dms|StartReplicationTaskAssessmentRun|4xx->4xx|$.message
Issue-Key: dms|DescribeReplicationTaskAssessmentRuns|4xx->4xx|$.message
Issue-Commit: 8c893f6ff97e340ef9163342cb96905ba2450da8

# dms assessment-run error faults and messages diverge from AWS

> _Note: this issue was identified against the code base at commit `8c893f6ff97e340ef9163342cb96905ba2450da8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeReplicationTaskAssessmentRuns

## Description
The emulator's DMS replication-task-assessment-run surface reports the wrong failure for every negative case the corpus exercises: one case is not reported as a failure at all, and the other three are reported with the wrong fault code and/or the wrong message text. This bundle has FOUR distinct causes, all in dms; all four must be closed.

Cause 1 of 4: DescribeReplicationTaskAssessmentRuns with a filter that matches nothing returns success instead of ResourceNotFoundFault. Fixture assessment-run-and-replication-config-unknown-arns, step task#7.
  AWS: Smithy: DescribeReplicationTaskAssessmentRuns errors = [ResourceNotFoundFault] (client, httpError 400). When the supplied Filters select no assessment run, AWS fails the call with HTTP 400 and __type ResourceNotFoundFault; the recorded message is 'No assessment runs found matching provided filters' — the whole string is fixed text for this error class, with no request- or state-derived parts.
  Emulator: answers HTTP 200 with a body carrying neither __type nor message (replay: 'status: expected 400, got 200; $.__type: missing; $.message: missing'), i.e. it treats an empty filter result as an empty successful list.
  Why: a client that probes for an assessment run by filter and expects the modeled ResourceNotFoundFault never sees the error path; SDK error handling and retry/branch logic keyed on ResourceNotFoundFault silently takes the success branch and reads an empty result set as 'no runs yet' rather than 'no such run'.
  Fix: DescribeReplicationTaskAssessmentRuns handler — the filter-evaluation step must raise ResourceNotFoundFault (400) when the filter matches no run instead of serializing an empty ReplicationTaskAssessmentRuns list.
  Traces: assessment-run-and-replication-config-unknown-arns#task#7.

Cause 2 of 4: StartReplicationTaskAssessmentRun with a ServiceAccessRoleArn that cannot be assumed returns S3AccessDeniedFault with an S3-authorization message instead of AccessDeniedFault with the assume-role message. Fixture assessment-run-and-replication-config-unknown-arns, step task#8.
  AWS: Smithy: StartReplicationTaskAssessmentRun.ServiceAccessRoleArn is @required; modeled errors include both AccessDeniedFault and S3AccessDeniedFault (client, httpError 400) — they are distinct classes. When the role itself cannot be assumed, AWS returns HTTP 400 __type AccessDeniedFault with the message "DMS was not able to assume role '<ServiceAccessRoleArn>'." Fixed text: "DMS was not able to assume role '" ... "'." ; the single variable part is the role ARN echoed verbatim from the request's ServiceAccessRoleArn. S3AccessDeniedFault is for the later case where an assumable role lacks a bucket permission, which is not the condition here.
  Emulator: answers HTTP 400 but with __type S3AccessDeniedFault and the message "Role '<roleArn>' is not authorized to perform PutObject on the bucket '<bucket>'" — it skips the assume-role check entirely and reports the downstream bucket-permission failure instead.
  Why: the two faults mean different remediations. A client (or operator runbook) that distinguishes 'fix the trust policy / role existence' (AccessDeniedFault) from 'fix the bucket policy' (S3AccessDeniedFault) is steered to the wrong fix, and code catching AccessDeniedFault does not catch this call at all.
  Fix: StartReplicationTaskAssessmentRun validation — order the pre-flight checks so the ServiceAccessRoleArn assume-role check runs before any result-location bucket permission check, and raise AccessDeniedFault with the assume-role message template.
  Traces: assessment-run-and-replication-config-unknown-arns#task#8 (and task#9 in the same cluster).

Cause 3 of 4: StartReplicationTaskAssessmentRun's not-found message for an unknown ReplicationTaskArn uses non-AWS wording. Fixtures assessment-run-and-replication-config-unknown-arns step task#10 and assessment-run-unknown-task-rejected step task#4.
  AWS: Smithy: StartReplicationTaskAssessmentRun.ReplicationTaskArn is @required; ResourceNotFoundFault is modeled (client, 400). The status (400) and code (ResourceNotFoundFault) already match; the message does not. AWS words it 'Replication Task with ARN <ReplicationTaskArn> could not be found.' Fixed text: 'Replication Task with ARN ' ... ' could not be found.' ; the one variable part is the task ARN taken from the request. The trailing period is part of the fixed text.
  Emulator: returns 'Replication Task ARN:<arn> does not exist' — different fixed text ('Replication Task ARN:' prefix, no space after the colon, 'does not exist', no terminating period).
  Why: the message is part of the contract. Clients, test suites and log scrapers that match on AWS's phrasing (or surface it to users) see text AWS never emits, so assertions and alert rules written against real DMS fail against the emulator.
  Fix: the StartReplicationTaskAssessmentRun handler's not-found path — emit the AWS message template, interpolating the request's ReplicationTaskArn.
  Traces: assessment-run-and-replication-config-unknown-arns#task#10, assessment-run-unknown-task-rejected#task#4.

Cause 4 of 4: DescribeReplicationTaskAssessmentRuns reports a task-not-found message instead of the filter-no-match message. Fixture assessment-run-unknown-task-rejected, step task#5.
  AWS: Smithy: DescribeReplicationTaskAssessmentRuns errors = [ResourceNotFoundFault] (client, 400); the operation takes Filters, not a required task ARN. When a replication-task-arn filter selects nothing, AWS returns 400 ResourceNotFoundFault with 'No replication tasks found using provided filter.' — entirely fixed text for this error class, with no value interpolated from the request.
  Emulator: returns 400 ResourceNotFoundFault but with 'Replication Task ARN:<arn> does not exist', i.e. it reuses the per-ARN lookup message of a Start-style call for a filter-based Describe.
  Why: Describe's filter semantics are reported as a single-resource lookup failure; a client cannot tell 'your filter matched nothing' from 'this specific ARN is gone', and message-based assertions against real DMS fail.
  Fix: DescribeReplicationTaskAssessmentRuns handler/validation — give the filter-no-match path its own ResourceNotFoundFault message rather than delegating to the task-ARN lookup error.
  Traces: assessment-run-unknown-task-rejected#task#5.

Related open issues that do NOT cover these: 20261201T202847Z-dms-instance-profile-responses-and-errors-diverge-from.md (instance-profile operations only — it owns the CreateInstanceProfile/DescribeInstanceProfiles clusters in this same replay) and 20261206T003912Z-dms-createdatamigration-stub.md (unrelated unimplemented operation).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (emulator_up=true, 227 steps, 95 mismatched).

Cause 1 — DescribeReplicationTaskAssessmentRuns, assessment-run-and-replication-config-unknown-arns#task#7:
  expected: HTTP 400, $.__type = 'ResourceNotFoundFault', $.message = 'No assessment runs found matching provided filters'
  actual:   HTTP 200, $.__type missing, $.message missing

Cause 2 — StartReplicationTaskAssessmentRun, assessment-run-and-replication-config-unknown-arns#task#8 (also task#9):
  expected: HTTP 400, $.__type = 'AccessDeniedFault', $.message = "DMS was not able to assume role '<ServiceAccessRoleArn>'."
  actual:   HTTP 400, $.__type = 'S3AccessDeniedFault', $.message = "Role '<roleArn>' is not authorized to perform PutObject on the bucket '<bucket>'"

Cause 3 — StartReplicationTaskAssessmentRun, assessment-run-and-replication-config-unknown-arns#task#10 (also assessment-run-unknown-task-rejected#task#4):
  expected: HTTP 400 ResourceNotFoundFault, $.message = 'Replication Task with ARN <ReplicationTaskArn> could not be found.'
  actual:   HTTP 400, $.message = 'Replication Task ARN:<ReplicationTaskArn> does not exist'

Cause 4 — DescribeReplicationTaskAssessmentRuns, assessment-run-unknown-task-rejected#task#5:
  expected: HTTP 400 ResourceNotFoundFault, $.message = 'No replication tasks found using provided filter.'
  actual:   HTTP 400, $.message = 'Replication Task ARN:<ReplicationTaskArn> does not exist'

Model evidence (Smithy, services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101): DescribeReplicationTaskAssessmentRuns errors=[ResourceNotFoundFault(400)]; StartReplicationTaskAssessmentRun errors include AccessDeniedFault(400), S3AccessDeniedFault(400), ResourceNotFoundFault(400), with ReplicationTaskArn / ServiceAccessRoleArn / ResultLocationBucket / AssessmentRunName all @required.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture assessment-run-and-replication-config-unknown-arns step task#7 — call DescribeReplicationTaskAssessmentRuns with Filters selecting an assessment run that does not exist; observe 200 with an empty list instead of 400 ResourceNotFoundFault 'No assessment runs found matching provided filters'.
3. Cause 2: replay the same fixture step task#8 — call StartReplicationTaskAssessmentRun with a ServiceAccessRoleArn that cannot be assumed (plus a non-existent ResultLocationBucket); observe 400 S3AccessDeniedFault with the PutObject message instead of 400 AccessDeniedFault "DMS was not able to assume role '<ServiceAccessRoleArn>'."
4. Cause 3: replay the same fixture step task#10 — call StartReplicationTaskAssessmentRun with an unknown ReplicationTaskArn; observe the message 'Replication Task ARN:<arn> does not exist' instead of 'Replication Task with ARN <arn> could not be found.'
5. Cause 4: replay fixture assessment-run-unknown-task-rejected step task#5 — call DescribeReplicationTaskAssessmentRuns filtered on an unknown replication-task ARN; observe the task-lookup message instead of 'No replication tasks found using provided filter.'
