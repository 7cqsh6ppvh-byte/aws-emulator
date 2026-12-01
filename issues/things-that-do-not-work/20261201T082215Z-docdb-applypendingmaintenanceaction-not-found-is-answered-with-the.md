Issue-Source: trace-sweep-divergence
Issue-Trace: docdb-instance-not-found-envelope-variants
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: docdb-instance-not-found-envelope-variants
Issue-Shape-Id: com.amazonaws.docdb#AmazonRDSv19
Issue-Key: docdb|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: docdb|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: docdb|ApplyPendingMaintenanceAction|4xx->4xx|status
Issue-Commit: 743fb76da21a302763cfc3f74f31e15ca25f077c

# DocDB ApplyPendingMaintenanceAction not-found is answered with the Amazon RDS view's 400 InvalidParameterValue instead of 404 ResourceNotFoundFault

> _Note: this issue was identified against the code base at commit `743fb76da21a302763cfc3f74f31e15ca25f077c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction

## Description
Cause 1 of 1: a docdb ApplyPendingMaintenanceAction whose ResourceIdentifier names no cluster or instance of the store is refused with the wrong status, the wrong error code and the wrong message — the refusal is the Amazon RDS view's parameter-value refusal, not DocumentDB's not-found fault.

AWS: smithy_query(query='operation', operation='ApplyPendingMaintenanceAction', model_path='services/service-com-amazonaws-docdb-amazonrdsv19/smithy-model/com-amazonaws-docdb-amazonrdsv19.json') declares exactly three errors for this operation, among them ResourceNotFoundFault with errorKind client, httpError 404 and awsQueryError {code: 'ResourceNotFoundFault', httpResponseCode: 404}; the shape's own documentation is "The specified resource ID was not found." So a ResourceIdentifier selecting nothing is a 404 whose ErrorResponse.Error.Code is 'ResourceNotFoundFault'. The MESSAGE is recorded behavior: the fixed text 'Resource not found: ' followed by the resource the identifier ADDRESSES — the resource id, which for a caller that passed an ARN of this service is the id inside it (the 'my-cluster' of arn:aws:rds:<region>:<account>:cluster:my-cluster), never the whole ARN and never an ARN the service built for itself. This crate already states that rule: resource_not_found_message / addressed_resource in services/service-com-amazonaws-docdb-amazonrdsv19/src/ops/apply_pending_maintenance_action.rs (lines 135-167).
Emulator: status 400 instead of 404, '$.ErrorResponse.Error.Code: value_mismatch (expected "ResourceNotFoundFault", got "InvalidParameterValue")' and '$.ErrorResponse.Error.Message: value_mismatch (expected "Resource not found: <cluster-id>", got "Unknown resource: arn:aws:rds:<region>:<account>:cluster:<cluster-id>")'. That wording and that classification are the SIBLING Amazon RDS view's, verbatim: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/apply_pending_maintenance_action.rs lines 154-178 define unknown_resource_message as format!("Unknown resource: {resource_identifier}") and unresolved_resource as InvalidParameterValue (HTTP 400), documented there as "Amazon RDS judges this member as a parameter value rather than resolving it as a resource". The docdb view's own handler would have produced exactly the recorded 404 and sentence, so the response did not come from it. Hypothesis: a docdb-addressed ApplyPendingMaintenanceAction Query call is dispatched to the Amazon RDS view of the shared amazonrdsv19 front door (the three views — docdb, rds, neptune — share sdkId/signing name), so this engine's not-found contract is replaced by RDS's parameter-value contract.
Why: 404 vs 400 and ResourceNotFoundFault vs InvalidParameterValue are different error classes for an SDK. A client that catches DocumentDB's ResourceNotFoundFault to treat a missing cluster as a normal outcome (a delete/retry/poll loop, or a provisioning script that tolerates 'not there yet') never catches it: it sees a 400 parameter-validation failure, which SDK retry policies and error handlers treat as a non-retryable bad request and surface as a bug in the caller's own arguments. The message also leaks an ARN the caller never sent instead of echoing the resource it has to correct.
Fix: the docdb view's ApplyPendingMaintenanceAction must serve this refusal — its handler already resolves the identifier through resolve_cluster_key/resolve_instance_key and answers resource_not_found(addressed_resource(requested)) (src/ops/apply_pending_maintenance_action.rs lines 228-246). The defect is upstream of it, in the front-door dispatch that chooses WHICH view of com.amazonaws...amazonrdsv19 serves a Query action for a docdb-addressed request; a docdb request must reach the docdb operation, not the rds crate's. If dispatch is intentionally shared, the shared path must take the not-found classification and wording of the view the request addressed.
Note: the resolved issue 20261104T121159Z-docdb-applypendingmaintenanceaction-answers-an-unknown-resource-with-400.md describes this same symptom and sits in the RESOLVED folder, so it does not cover this failure; the current replay still reports it, which makes this a regression of that fix. No open issue names it.
Traces: docdb-instance-not-found-envelope-variants#task#5.

## Evidence
Fixture docdb-instance-not-found-envelope-variants, step task#5, ApplyPendingMaintenanceAction — expected status 404, actual status 400.
Expected (AWS, recorded): status 404; $.ErrorResponse.Error.Code = 'ResourceNotFoundFault'; $.ErrorResponse.Error.Message = 'Resource not found: sim2real-probe-docdb-nocluster-1b7fe834'. Fixed text: 'Resource not found: '. Variable part: the resource the ResourceIdentifier addresses — here the cluster identifier taken from the request (the id inside the ARN the caller sent); the identifier value itself is a per-run name.
Actual (emulator): status 400; Error.Code 'InvalidParameterValue'; Error.Message 'Unknown resource: arn:aws:rds:us-west-2:000000000000:cluster:sim2real-probe-docdb-nocluster-1b7fe834' — fixed text 'Unknown resource: ' (the Amazon RDS view's sentence) over a whole ARN, with region and account being environment values.
Replay verdict: mismatch, divergence key 'service=docdb|ApplyPendingMaintenanceAction|status=404->400|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status'.
Model: ApplyPendingMaintenanceAction errors = InvalidDBClusterStateFault (400), InvalidDBInstanceStateFault (400, awsQuery code 'InvalidDBInstanceState'), ResourceNotFoundFault (404, awsQuery code 'ResourceNotFoundFault'); InvalidParameterValue is not among them.
Code read: docdb src/ops/apply_pending_maintenance_action.rs:135-167 (the correct 404 sentence) and :228-246 (the resolution that raises it) versus rds src/ops/apply_pending_maintenance_action.rs:154-178 (the 400 'Unknown resource: <value>' refusal actually served).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay fixture docdb-instance-not-found-envelope-variants up to step task#5: a docdb ApplyPendingMaintenanceAction Query call whose ResourceIdentifier is a cluster ARN (arn:aws:rds:<region>:<account>:cluster:<id>) for a cluster that was never created, with a valid ApplyAction ('system-update') and OptInType ('immediate').
3. Observed: HTTP 400 with ErrorResponse.Error.Code 'InvalidParameterValue' and Message 'Unknown resource: <the whole ARN>'.
4. Expected: HTTP 404 with ErrorResponse.Error.Code 'ResourceNotFoundFault' and Message 'Resource not found: <the resource id the identifier addresses>'.
5. Equivalently, replay the whole simparity-wire-aws-v1 corpus and read the docdb ApplyPendingMaintenanceAction divergence cluster.
