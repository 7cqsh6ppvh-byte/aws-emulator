Issue-Source: trace-sweep-divergence
Issue-Trace: rds-describe-db-instances-by-arn
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-describe-db-instances-by-arn rds-maintenance-and-account-attributes
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBInstances|2xx->4xx|$
Issue-Key: rds|DescribeDBInstances|2xx->4xx|$.DescribeDBInstancesResponse
Issue-Key: rds|DescribeDBInstances|2xx->4xx|$.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.DBInstanceStatus
Issue-Key: rds|DescribeDBInstances|2xx->4xx|status
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|status
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# rds resolves a resource ARN wrongly: DescribeDBInstances by ARN 404s and ApplyPendingMaintenanceAction misclassifies an unknown ARN

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
Two RDS operations that accept a DB-resource ARN as an identifier do not resolve ARNs the way AWS does: one fails to find an existing instance named by its ARN, the other refuses an unknown ARN in the wrong error class and with its own wording. 2 causes in this bundle.

Cause 1 of 2: DescribeDBInstances cannot look an instance up by its ARN.
AWS: Smithy: DescribeDBInstancesMessage$DBInstanceIdentifier is documented as 'The user-supplied instance identifier or the Amazon Resource Name (ARN) of the DB instance. If this parameter is specified, information from only the specific DB instance is returned. This parameter isn't case-sensitive.' So passing the ARN of an existing, available DB instance returns 200 with that one DBInstance in DBInstances; DBInstanceNotFoundFault (404, error code DBInstanceNotFound) is reserved for an identifier that matches no existing instance.
Emulator: DescribeDBInstances with the instance's own DBInstanceArn as DBInstanceIdentifier answers 404 instead of 200, for an instance the emulator itself had just created and that is reachable by its bare identifier. The fixture's wait-for-available poll therefore never observes the instance and the step is capped at its 60s poll budget with no envelope at all.
Why: every client that holds an ARN rather than a bare identifier — CloudFormation, tagging, cross-service resolution, anything that round-trips DBInstanceArn out of a create response — gets 'not found' for a resource that exists, so ARN-keyed discovery and any wait-until-available built on it fail outright.
Fix: the DescribeDBInstances handler's identifier resolution must accept an ARN form of DBInstanceIdentifier (parsing out the resource name, case-insensitively) as well as the bare identifier, before falling through to DBInstanceNotFoundFault.
Traces: rds-describe-db-instances-by-arn#task#2.

Cause 2 of 2: ApplyPendingMaintenanceAction refuses an unknown resource ARN as 404 ResourceNotFoundFault instead of 400 InvalidParameterValue.
AWS: recorded behavior only for the class choice — the Smithy model binds ResourceNotFoundFault (404) to ApplyPendingMaintenanceAction, but the recording shows AWS answering an ApplyPendingMaintenanceAction whose ResourceIdentifier is a well-formed DB-instance ARN naming no existing instance with HTTP 400 and ErrorResponse.Error.Code 'InvalidParameterValue'. The message's fixed text is 'Unknown resource: ' and its single variable part is the ResourceIdentifier exactly as supplied in the request (the full ARN), giving 'Unknown resource: <ResourceIdentifier>'.
Emulator: answers HTTP 404 with Error.Code 'ResourceNotFoundFault' and the emulator-authored message 'Resource not found: <bare identifier>' — a different status, a different error code, different fixed text ('Resource not found: ' for 'Unknown resource: '), and a variable part reduced to the bare instance name instead of the ARN the caller passed.
Why: a client branching on the status or the error code takes the retry/not-found path AWS does not put it on, and a client that logs or matches on the message text sees wording AWS never emits; the truncated identifier also hides which resource was rejected when the caller only ever held an ARN.
Fix: the ApplyPendingMaintenanceAction handler's resource resolution and its error construction — an unresolvable ResourceIdentifier must raise the 400 InvalidParameterValue class with AWS's 'Unknown resource: <ResourceIdentifier>' text, echoing the identifier as supplied.
Traces: rds-maintenance-and-account-attributes#task#3.

The open issues 20261125T233840Z-rds-stopdbinstanceautomatedbackupsreplication-never-resolves-the-source-instance-so.md and 20261127T014232Z-rds-stopdbinstanceautomatedbackupsreplication-again-resolves-the-source-instance-first.md concern source-instance resolution on a different operation and carry neither of these replay keys, so they do not cover this finding.

## Evidence
DescribeDBInstances (rds-describe-db-instances-by-arn#task#2): expected status 200, got 404; the step's poll for the available instance was capped at 60s having never received the expected DescribeDBInstancesResponse (expected $.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance with DBInstanceStatus 'available' and DBInstanceArn 'arn:aws:rds:<region>:<account>:db:<identifier>' — the ARN the request used as DBInstanceIdentifier).
ApplyPendingMaintenanceAction (rds-maintenance-and-account-attributes#task#3): expected status 400, got 404; $.ErrorResponse.Error.Code expected 'InvalidParameterValue', got 'ResourceNotFoundFault'; $.ErrorResponse.Error.Message expected 'Unknown resource: arn:aws:rds:us-east-1:000000000000:db:nonexistent-db-probe', got 'Resource not found: nonexistent-db-probe'. Fixed text: 'Unknown resource: '; variable part: the request's ResourceIdentifier verbatim (the ARN above is this recording's value, not part of the template).

## Steps to Reproduce
1. Replay fixture rds-describe-db-instances-by-arn step task#2: create a DB instance, then call DescribeDBInstances with DBInstanceIdentifier set to that instance's DBInstanceArn. Expect 200 with the single matching DBInstance; the emulator answers 404.
2. Replay rds-maintenance-and-account-attributes step task#3: call ApplyPendingMaintenanceAction with ResourceIdentifier set to a well-formed DB-instance ARN that names no existing instance. Expect 400 / InvalidParameterValue / 'Unknown resource: <the ARN as supplied>'; the emulator answers 404 / ResourceNotFoundFault / 'Resource not found: <bare identifier>'.
