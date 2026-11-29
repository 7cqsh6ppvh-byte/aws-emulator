Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: application-signals.slo-duplicate-name-conflict-rejected
Issue-Shape-Id: com.amazonaws.applicationsignals#ApplicationSignals
Issue-Key: application-signals.slo-duplicate-name-conflict-rejected|run#11|AssertionError|assert message == "A resource with the same identifier already exists", (
Issue-Commit: e24fddd42b5bf308819be4a2a8c55f42c52795fd

# application-signals CreateServiceLevelObjective duplicate-Name ConflictException message echoes the existing SLO's ARN instead of AWS's generic conflict sentence (sequential path)

> _Note: this issue was identified against the code base at commit `e24fddd42b5bf308819be4a2a8c55f42c52795fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateServiceLevelObjective

## Description
Related open issues (neither carries this check's current replay key, so this failure is NOT covered by them and is filed here): 20261029T192739Z-application-signals-words-seven-refusal-messages-differently-from.md bundles seven refusal-message divergences for this service and its Cause 4 describes this same duplicate-Name wording, but its recorded Issue-Key for this check no longer matches the replayed failure, so the suite reports this check as unowned; and 20261102T091730Z-application-signals-createservicelevelobjective-duplicate-name-conflictexception-under-concurrency.md covers the CONCURRENT entry into the same uniqueness guard. A fixer closing either of those should re-replay the check listed below as well — one correction in the duplicate-Name branch closes all three entries, and the sequential and concurrent paths must emit the IDENTICAL sentence.

Cause 1 of 1: CreateServiceLevelObjective duplicate-Name ConflictException message on the sequential path.

AWS: Smithy (services/service-com-amazonaws-applicationsignals-applicationsignals/smithy-model/com-amazonaws-applicationsignals-applicationsignals.json): CreateServiceLevelObjective POST /slo, success code 200; input member Name required, target ServiceLevelObjectiveName with pattern ^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$; SliConfig and RequestBasedSliConfig both optional; modeled errors AccessDeniedException(403), ConflictException(409), ServiceQuotaExceededException(402), ThrottlingException(429), ValidationException(400). ConflictException is a client error with httpError 409 and a single required member Message. The model does not state the message text, so: recorded behavior only for the wording — creating a second SLO whose Name already exists in the account is refused 409 ConflictException with Message `A resource with the same identifier already exists`. That entire sentence is FIXED text: NO trailing period and NO variable parts at all — it does not name the SLO, its Name, or its ARN. AWS keeps this field generic and identifier-free.

Emulator: the status and error code are correct (409 ConflictException, and the duplicate create correctly leaves the original SLO's Description and Arn untouched). What diverges is the Message: the emulator answers the crate's generic already-exists template, `Slo with arn 'arn:aws:application-signals:<region>:<account>:slo/<Name>' already exists.` — fixed text `Slo with arn '` ... `' already exists.` with the EXISTING SLO's computed ARN interpolated as the variable part, plus a trailing period AWS does not send. The region, account id and SLO name seen in the replay are one run's values; the defect is the template, not the values.

Why: a client that creates SLOs idempotently (a provisioner, a Terraform/CDK-style converger, a retry wrapper) distinguishes "this name is already taken" from other 409s by the message and logs or surfaces it verbatim; it never matches AWS's "same identifier" phrasing and so misclassifies the conflict. The emulator also discloses the ARN of a resource in a field AWS deliberately keeps generic, so a caller learns an identifier from AWS's own contract that real AWS does not reveal here.

Fix: the duplicate-Name branch of the CreateServiceLevelObjective handler / the SLO store's Name-uniqueness check — it must word this operation's own conflict sentence rather than delegating to the crate's shared ARN-echoing already-exists message helper.

Traces: application-signals.slo-duplicate-name-conflict-rejected

## Evidence
Check application-signals.slo-duplicate-name-conflict-rejected, verdict [mismatch], assertion at check_application_signals_slo_duplicate_name_conflict_rejected.py line 43:

  AssertionError: expected the duplicate-name conflict message, got "Slo with arn 'arn:aws:application-signals:us-west-2:000000000000:slo/sim2real-slo-09086421f55a' already exists."

Assertions that PASSED immediately before, bounding the defect to the message alone:
  - the first CreateServiceLevelObjective succeeded and returned an Arn
  - the duplicate attempt raised ClientError with Error.Code == "ConflictException" (code and 409 classification correct)

Divergence quoted exactly:
  status/code: 409 ConflictException — CORRECT, not part of this defect
  message expected: `A resource with the same identifier already exists`  (entirely fixed text; no trailing period; no variable parts)
  message actual:   `Slo with arn '<arn>' already exists.`  (fixed text `Slo with arn '` ... `' already exists.`, with the existing SLO's computed ARN as the interpolated variable part, plus a trailing period)

The region `us-west-2`, account id `000000000000` and the `sim2real-slo-<suffix>` name in the actual message are per-run values of this replay, not part of the requirement; the requirement is that no ARN appears in the message at all.

Model citation: CreateServiceLevelObjective POST /slo, code 200; ConflictException errorKind client, httpError 409, required member Message.

## Steps to Reproduce
Boot the emulator and point a botocore `application-signals` client at it.

1. Pick a fresh SLO Name N matching ^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$.
2. CreateServiceLevelObjective(Name=N, Description="original", RequestBasedSliConfig=<a valid RequestBasedSliMetricConfig with a TotalRequestCountMetric and a MonitoredRequestCountMetric.BadCountMetric, Period 300, Stat Sum>, Tags=[...]). It succeeds; keep the returned Slo.Arn.
3. CreateServiceLevelObjective again with the SAME Name=N, a different Description and any valid config.
4. It is refused with Error.Code == "ConflictException" (correct), but Error.Message is "Slo with arn '<the existing SLO's ARN>' already exists." instead of the expected "A resource with the same identifier already exists" (no trailing period, no ARN).
5. GetServiceLevelObjective(Id=<the Arn from step 2>) confirms the original is unchanged (Description still 'original') — that part is correct.

Cleanup: DeleteServiceLevelObjective(Id=<the Arn>).
