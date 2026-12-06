Issue-Source: trace-sweep-divergence
Issue-Trace: rds-maintenance-and-account-attributes
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-maintenance-and-account-attributes
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: rds|ApplyPendingMaintenanceAction|4xx->4xx|status
Issue-Commit: 72ef480abf6b97a5bab97b1a47a513fcc5ffb598

# rds REOPENS: ApplyPendingMaintenanceAction again refuses an unresolvable DB ARN with 404 ResourceNotFoundFault instead of 400 InvalidParameterValue

> _Note: this issue was identified against the code base at commit `72ef480abf6b97a5bab97b1a47a513fcc5ffb598`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction

## Description
1 net-new (regressed) root cause in the RDS control plane: ApplyPendingMaintenanceAction mis-classifies a well-formed ARN that names a resource which does not exist. This divergence was previously filed as wire issue 20261111T235056Z-rds-applypendingmaintenanceaction-answers-an-unknown-resource-arn-with.md and that issue is now in the RESOLVED folder, but the recorded fixture still diverges on this replay, so the behaviour is back (or was never actually changed on the wire path). A resolved issue does not cover a failure, hence this net-new filing.

Cause 1 of 1: ApplyPendingMaintenanceAction called with a syntactically valid DB-instance ARN whose identifier names no DB instance is refused with the wrong status class, the wrong error code and a differently worded message.

AWS: recorded behavior only for the unknown-ARN classification. Smithy (com.amazonaws.rds#AmazonRDSv19, ApplyPendingMaintenanceAction) binds exactly four errors to the operation — InvalidDBClusterGroupStateFault (httpError 400, awsQueryError code InvalidDBClusterGroupState), InvalidDBClusterStateFault (400, awsQueryError code InvalidDBClusterStateFault), InvalidDBInstanceStateFault (400, awsQueryError code InvalidDBInstanceState) and ResourceNotFoundFault (404, awsQueryError code ResourceNotFoundFault); InvalidParameterValue is NOT bound to the operation, so the model alone does not decide this case. The recorded response does: for a well-formed ARN of the form arn:aws:rds:<region>:<account>:db:<identifier> that resolves to nothing, RDS answers HTTP 400 with the Query-protocol ErrorResponse Error.Code 'InvalidParameterValue' and Error.Message 'Unknown resource: <resource-arn>'. Message decomposition: 'Unknown resource: ' is the FIXED text; the part after it is a value taken verbatim from the request's ResourceIdentifier member — the FULL ARN exactly as the caller sent it, never the bare identifier. (Hypothesis: RDS validates ResourceIdentifier as a parameter value instead of resolving it as a resource, which is why an unresolvable-but-well-formed ARN is reported as a bad parameter value rather than a missing resource. The recording is the requirement either way.)

Emulator: the same call answers HTTP 404 with Error.Code 'ResourceNotFoundFault' and Error.Message 'Resource not found: <bare identifier>' — a different status class, a different error code, a different fixed sentence ('Resource not found: '), and a variable part that is the identifier parsed out of the ARN rather than the ARN the request carried.

Why: a client relying on AWS's behavior gets its error handling inverted twice over. Code that branches on the HTTP status sees 404 where AWS sends 400, so SDK/middleware error-classification and retry layers route the failure down a different path. Code that branches on Error.Code — idempotent teardown or maintenance sweepers that swallow one specific code, or validation surfaces that map InvalidParameterValue to 'you sent a bad ARN' — never matches, so a rejected-parameter failure is reported as a vanished resource and the caller either retries forever or surfaces the wrong fault. Message-matching clients fail too, because both the fixed sentence and the interpolated value differ.

Note on neighbouring issues: the resolved behavioral issues 20261111T084329Z-rds-four-control-plane-validation-and-representation-divergences.md (Cause 1 of 4) and 20261203T084805Z-rds-4-net-new-causes-applypendingmaintenanceaction-not-found.md assert the OPPOSITE direction for this same operation — that 404 ResourceNotFoundFault with 'Resource not found: <identifier>' is correct. The emulator today serves exactly what those asked for and therefore diverges from the recording. The recorded AWS wire response is the authority for the unresolvable-ARN path: it must be 400 / InvalidParameterValue / 'Unknown resource: <arn>'. Neither of those issues covers this divergence, and fixing this must not be done by reverting half of them — genuine state faults and real ResourceNotFoundFault paths on other operations stay as they are.

Fix: the ARN-resolution / not-found branch of the ApplyPendingMaintenanceAction handler in the rds service crate, together with the error construction it calls — the unresolvable-ResourceIdentifier branch must raise the 400 InvalidParameterValue parameter error carrying the request's ResourceIdentifier ARN verbatim, instead of the 404 ResourceNotFoundFault it raises today. Any shared not-found helper used by other RDS operations must keep its current behaviour for those operations.

Traces: rds-maintenance-and-account-attributes#task#3.

## Evidence
Cause 1 — fixture rds-maintenance-and-account-attributes, step task#3, operation ApplyPendingMaintenanceAction (service rds, Query protocol):

  Expected (recorded AWS response): HTTP 400
    $.ErrorResponse.Error.Code    = 'InvalidParameterValue'
    $.ErrorResponse.Error.Message = 'Unknown resource: arn:aws:rds:us-east-1:000000000000:db:nonexistent-db-probe'

  Actual (emulator): HTTP 404
    $.ErrorResponse.Error.Code    = 'ResourceNotFoundFault'
    $.ErrorResponse.Error.Message = 'Resource not found: nonexistent-db-probe'

  Replay verdict: mismatch (affected_count 1); divergence_key service=rds|ApplyPendingMaintenanceAction|status=400->404|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status

  Message decomposition: fixed text 'Unknown resource: '; variable part = the request's ResourceIdentifier ARN. The arn:aws:rds:us-east-1:000000000000:db:nonexistent-db-probe string above is this recording's value filling that slot (region, account and identifier differ per environment) and is not itself part of the requirement. The emulator's 'Resource not found: ' prefix is not AWS's fixed text for this error class, and it substitutes the bare DB identifier for the ARN.

  Model citation: Smithy ApplyPendingMaintenanceAction errors = InvalidDBClusterGroupStateFault (400), InvalidDBClusterStateFault (400), InvalidDBInstanceStateFault (400, awsQueryError InvalidDBInstanceState), ResourceNotFoundFault (404, awsQueryError ResourceNotFoundFault). InvalidParameterValue is not bound to the operation, hence 'recorded behavior only' for the unknown-ARN classification.

  Prior art: identical wire divergence filed as 20261111T235056Z-rds-applypendingmaintenanceaction-answers-an-unknown-resource-arn-with.md (now resolved) — the same fixture/step diverges again on this replay.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus: replay_wire_corpus().
2. The divergence is fixture `rds-maintenance-and-account-attributes`, step `task#3`.
3. Manually: against the rds endpoint, call ApplyPendingMaintenanceAction with a well-formed but unresolvable DB ARN, e.g. ResourceIdentifier='arn:aws:rds:<region>:<account>:db:<identifier that does not exist>', ApplyAction='system-update', OptInType='immediate'.
4. Read the HTTP status and the Query ErrorResponse body. Expected: 400 with Error.Code 'InvalidParameterValue' and Error.Message 'Unknown resource: <the ResourceIdentifier ARN exactly as sent>'. Observed: 404 with Error.Code 'ResourceNotFoundFault' and Error.Message 'Resource not found: <bare identifier>'.
5. Confirm the positive control still works: ApplyPendingMaintenanceAction against the ARN of a real, available instance must not be refused with a parameter error.
6. Re-replay fixture rds-maintenance-and-account-attributes step task#3 to confirm a fix.
