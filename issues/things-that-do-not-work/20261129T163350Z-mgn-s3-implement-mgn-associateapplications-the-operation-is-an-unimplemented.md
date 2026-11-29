Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn__s3.exported-inventory-reimport-updates-application-in-place
Issue-Key: mgn__s3|AssociateApplications|NotImplemented
Issue-Commit: aa52de8489007bacfd71d450e4477d34e82cdde5

# Implement mgn AssociateApplications: the operation is an unimplemented scaffold stub answering NotImplemented, so no application can be associated to a wave

> _Note: this issue was identified against the code base at commit `aa52de8489007bacfd71d450e4477d34e82cdde5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateApplications

## Description
One root cause, grounded in 1 failing behavioral check. The replay marked this check neither OWNED nor ALREADY FILED (the auto-filed stub issue in this group, 20261127T193651Z-mgn-startexport-stub.md, names StartExport and covers the OTHER mgn check only). No open mgn issue names AssociateApplications: 20261022T132055Z (InitializeService), 20261023T003710Z (tag API / CreateLaunchConfigurationTemplate / initialization gate) and 20261104T100723Z (204 Content-Length) are unrelated.

Cause 1 of 1 — AssociateApplications is a scaffold stub and refuses every call.
AWS: Smithy (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json): AssociateApplications is POST /AssociateApplications, documented "Associate applications to wave", @idempotent, input waveID (required, @length 22..22, pattern ^wave-[0-9a-zA-Z]{17}$), applicationIDs (required, @length 1..50) and optional accountID (@length 12..12); it returns an EMPTY body with HTTP 200 on success, and models only ConflictException (409), ResourceNotFoundException (404), ServiceQuotaExceededException (402) and UninitializedAccountException (400). After a successful call the named applications belong to the wave: ListApplications reports each application's waveID, and an inventory StartExport writes the wave id and name beside the application row.
Emulator: every call is refused with error code NotImplemented and the message "operation AssociateApplications is scaffolded but not implemented in this emulator" — a code the model does not declare for this operation. The handler is the scaffold stub at services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/associate_applications.rs, whose handle() ends in Err(crate::scaffolded::Scaffolded::not_implemented("AssociateApplications")) (SCAFFOLDED marker on line 4). Note for the fixer: the same check's teardown calls DisassociateApplications, which must round-trip once this is implemented.
Why: wave membership is the backbone of an MGN migration plan. With this operation refused, no client can place an application in a wave, so every downstream behavior that reads membership — ListApplications' waveID, the inventory export's wave columns, and the re-import that updates an application in place — is unreachable, and the refusal arrives under an error code no AWS SDK models for this call, so clients see an unmodeled failure instead of a modeled one.
Fix: implement handle() in services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/associate_applications.rs — resolve the wave and each application in the mgn crate's state, refuse an unknown id with the modeled ResourceNotFoundException (404), record the membership idempotently (a repeat call must stay a 200 with an empty body), and delete the SCAFFOLDED marker line; the state change must be visible to ListApplications (waveID) and to the inventory export.
Traces: mgn__s3.exported-inventory-reimport-updates-application-in-place.

## Evidence
Suite simparity-behavioral-aws-v1, replayed against the emulator booted from this checkout. bootstrap_signal false — mgn answered (CreateWave and CreateApplication succeeded in this very check). Service heading mgn__s3: 2 failed, 1 of them marked ALREADY FILED against the StartExport stub and skipped.

[error] mgn__s3.exported-inventory-reimport-updates-application-in-place
  botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the AssociateApplications operation: operation AssociateApplications is scaffolded but not implemented in this emulator
  The check had already created a bucket (tagged), a wave via CreateWave and an application via CreateApplication(description='before'); the failing call is mgn.associate_applications(waveID=<wave-...>, applicationIDs=[<app id>]).
  Expected: HTTP 200 with an empty body, after which ListApplications(filters={'applicationIDs':[id]}) reports the application with waveID = the wave, StartExport writes a CSV row carrying mgn:app:id, mgn:wave:id and mgn:wave:name, and re-importing that row with an edited description modifies the same application (createdCount 0, modifiedCount 1).
  Actual: the modeled operation answers an unmodeled NotImplemented and the scenario stops there.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 suite, mgn__s3 group.
2. By hand: CreateWave(name=...) and CreateApplication(name=..., description='before'), then call AssociateApplications(waveID=<wave id>, applicationIDs=[<application id>]). Today it answers NotImplemented 'operation AssociateApplications is scaffolded but not implemented in this emulator'; require HTTP 200 with an empty body.
3. Require the membership to be readable: ListApplications(filters={'applicationIDs': [<id>]}) reports exactly one row whose waveID is the wave.
4. Require idempotency (the model marks the operation @idempotent): repeat the identical call and require another 200 with an empty body and no duplicate membership.
5. Require the modeled refusals: an unknown waveID or applicationID answers ResourceNotFoundException (404), not NotImplemented.
6. Require the teardown path: DisassociateApplications(waveID, applicationIDs) removes the membership.
7. After the fix, re-replay mgn__s3.exported-inventory-reimport-updates-application-in-place end to end (export → CSV row carrying the wave id/name → edited re-import reporting createdCount 0 / modifiedCount 1 → the application reading description 'after' and still in its wave).
