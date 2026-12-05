Issue-Source: trace-sweep-divergence
Issue-Trace: dms-metadata-model-import-needs-an-existing-project
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dms-metadata-model-import-needs-an-existing-project migration-project-unknown-identifier-rejected
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms|DescribeMigrationProjects|4xx->2xx|$.__type
Issue-Key: dms|DescribeMigrationProjects|4xx->2xx|$.message
Issue-Key: dms|DescribeMigrationProjects|4xx->2xx|status
Issue-Commit: 7fe092d7a6304fb8759434358d89a8fa76b1fd6f

# dms DescribeMigrationProjects returns empty success instead of ResourceNotFoundFault

> _Note: this issue was identified against the code base at commit `7fe092d7a6304fb8759434358d89a8fa76b1fd6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMigrationProjects

## Description
The emulator's DMS DescribeMigrationProjects treats a filtered lookup that selects no migration project as a successful empty listing, instead of raising the modeled not-found fault AWS answers with. This issue contains ONE cause.

Cause 1 of 1: DescribeMigrationProjects with a Filters entry that matches no migration project answers HTTP 200 with an empty/absent MigrationProjects result, instead of HTTP 400 ResourceNotFoundFault.
AWS: Smithy model services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json — operation DescribeMigrationProjects binds errors AccessDeniedFault, FailedDependencyFault and ResourceNotFoundFault (errorKind client, httpError 400); input DescribeMigrationProjectsMessage carries Filters (FilterList), MaxRecords, Marker. The recorded AWS response for a filter naming a migration project that does not exist is HTTP 400 with __type "ResourceNotFoundFault" and message "DMS can't find migration project that match the provided filters. Change the filter values, and try again." That message is entirely fixed text for this error class — AWS interpolates no request or state value into it (it does not echo the identifier or ARN that was filtered on), so the whole string is the requirement.
Emulator: HTTP 200 with no $.__type and no $.message — the filtered describe is served as a successful (empty) listing, so absence is indistinguishable from success.
Why: clients use a filtered DescribeMigrationProjects as the existence probe before an operation that requires the project (for example a metadata-model import, which is exactly the recorded flow) and to confirm a delete took effect. AWS's 400 ResourceNotFoundFault is the signal that the project is absent; a 200 with an empty list reads as "lookup succeeded", so the client proceeds against a project that does not exist, error-handling branches that wait for ResourceNotFoundFault are never taken, and absence assertions silently pass.
Fix: the DMS DescribeMigrationProjects handler's filter resolution — when Filters are supplied and select no migration project, raise ResourceNotFoundFault (HTTP 400) carrying AWS's fixed message, rather than serializing an empty MigrationProjects success body.
Traces: dms-metadata-model-import-needs-an-existing-project#task#1; same cause also at migration-project-unknown-identifier-rejected#task#4.

Note: the open issue 20261201T202847Z-dms-instance-profile-responses-and-errors-diverge-from.md owns the SAME class of defect for DescribeInstanceProfiles (its Cause 4). It does not cover DescribeMigrationProjects, whose replay key is filed here; a fix shared across the DMS filtered-describe handlers would close both, but this operation must be re-replayed on its own.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up; /__admin/health answered 200 and the data listener accepts).

Cause 1 — fixture dms-metadata-model-import-needs-an-existing-project, step task#1, operation DescribeMigrationProjects, expected 400 / actual 200:
  status: expected 400, got 200
  $.__type: missing (expected 'ResourceNotFoundFault', got None)
  $.message: missing (expected "DMS can't find migration project that match the provided filters. Change the filter values, and try again.", got None)
Cluster member with the identical divergence key (dms|DescribeMigrationProjects|status=400->200|keys=$.__type,$.message,status): migration-project-unknown-identifier-rejected#task#4.

Model evidence: DescribeMigrationProjects errors = [AccessDeniedFault, FailedDependencyFault, ResourceNotFoundFault], each client-kind with httpError 400; output DescribeMigrationProjectsResponse = {Marker, MigrationProjects: MigrationProjectList}. Message text taken from the recorded AWS response; it contains no per-run values (no ids, timestamps or request ids are asserted).

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture dms-metadata-model-import-needs-an-existing-project from trace set simparity-wire-aws-v1 and stop at step task#1: a DMS DescribeMigrationProjects call whose Filters entry names a migration-project identifier that was never created.
3. Observe the emulator answers HTTP 200 with an empty result and no __type/message. AWS answers HTTP 400 with __type "ResourceNotFoundFault" and message "DMS can't find migration project that match the provided filters. Change the filter values, and try again."
4. Confirm the same divergence at fixture migration-project-unknown-identifier-rejected, step task#4 (same operation, same filter-matches-nothing condition).
