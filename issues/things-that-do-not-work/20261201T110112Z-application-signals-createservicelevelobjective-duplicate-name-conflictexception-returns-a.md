Issue-Source: trace-sweep-divergence
Issue-Trace: application-signals-slo-error-paths
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: application-signals-slo-error-paths
Issue-Shape-Id: com.amazonaws.applicationsignals#ApplicationSignals
Issue-Key: application-signals|CreateServiceLevelObjective|4xx->4xx|$.Message
Issue-Commit: 87d5d169e0766d612a8b1789fe9c358f10c95215

# application-signals CreateServiceLevelObjective duplicate-Name ConflictException returns a generic conflict sentence instead of the recorded already-exists message

> _Note: this issue was identified against the code base at commit `87d5d169e0766d612a8b1789fe9c358f10c95215`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateServiceLevelObjective

## Description
Cause 1 of 1: the ConflictException Message the emulator sends when CreateServiceLevelObjective is called with an SLO Name that already exists diverges from the recorded wire response for that same path.

AWS: Smithy (services/service-com-amazonaws-applicationsignals-applicationsignals/smithy-model/com-amazonaws-applicationsignals-applicationsignals.json): CreateServiceLevelObjective POST /slo, success code 200; input member Name required, target ServiceLevelObjectiveName with pattern ^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$; modeled errors AccessDeniedException(403), ConflictException(409), ServiceQuotaExceededException(402), ThrottlingException(429), ValidationException(400). ConflictException is errorKind client, httpError 409, with a single required member Message, documented "This operation attempted to create a resource that already exists." The model does not state the message text, so: recorded behavior only for the wording. The recorded response for a create whose Name is already taken is HTTP 409, error code ConflictException, with Message of the form "Slo with arn '<the existing SLO's ARN>' already exists." Its FIXED text is "Slo with arn '" + "' already exists." (including the trailing period); its single VARIABLE part is the ARN of the already-existing SLO, which the service composes from the partition/region/account of the request and the Name taken from the request (arn:aws:application-signals:<region>:<account>:slo/<Name>). The status 409 and the error code ConflictException are not in question — both match.

Emulator: answers the right status and code (409 / ConflictException) but replaces the whole message template with the fixed string 'A resource with the same identifier already exists' — no "Slo with arn" prefix, no interpolated ARN, no trailing period. Replay detail for the diverging step: "$.Message: value_mismatch (expected \"Slo with arn 'arn:aws:application-signals:us-west-2:000000000000:slo/sim2real-probe-application-signals-slo-errors-a7ce4fa4' already exists.\", got 'A resource with the same identifier already exists')". The region us-west-2, the account id 000000000000 and the sim2real-probe-... name in the expected message are that recording's per-run values filling the template's variable part; the requirement is the template, i.e. that the message name the existing SLO's ARN in the "Slo with arn '<arn>' already exists." form.

Why: a client that creates SLOs idempotently (a provisioner, a converger, a retry wrapper) parses or logs this message to learn WHICH resource it collided with, and matches the already-exists phrasing to distinguish a name collision from other 409 ConflictExceptions. Against the emulator it gets a sentence that carries no identifier and does not match the phrasing it was written against, so the collision is reported without the conflicting ARN and the branch that recognises it never fires.

Fix: the duplicate-Name branch of the CreateServiceLevelObjective handler / the SLO store's Name-uniqueness check — the conflict path must emit this operation's recorded already-exists message, interpolating the existing SLO's ARN, rather than a generic identifier-free conflict sentence.

CONTRADICTION A FIXER MUST RECONCILE, NOT OSCILLATE ON: two OPEN behavioral issues assert the OPPOSITE wording for this very branch and are grounded in behavioral checks, not in this wire recording — 20261129T000639Z-application-signals-createservicelevelobjective-duplicate-name-conflictexception-message-echoes.md (sequential path, check application-signals.slo-duplicate-name-conflict-rejected) and 20261102T091730Z-application-signals-createservicelevelobjective-duplicate-name-conflictexception-under-concurrency.md (concurrent path, check application-signals.concurrent-create-slo-same-name-exactly-one-wins). Both demand exactly the generic sentence the emulator now sends, which is why this wire step regressed. Neither carries this step's replay key (the divergence reports owned_by empty), so neither covers this failure. Whichever wording is adopted, the sequential path, the concurrent path and this recorded wire path must all emit the SAME message, and all three replay units must be re-run before any of these issues is closed.

## Evidence
Fixture application-signals-slo-error-paths, step task#5, verdict mismatch, divergence_key service=application-signals|CreateServiceLevelObjective|status=409->409|keys=$.Message (affected_count 1; stub_path empty, owned_by empty).

expected status: 409
actual status:   409   (CORRECT, not part of this defect)
error code:      ConflictException   (CORRECT, not part of this defect)

$.Message expected: "Slo with arn 'arn:aws:application-signals:us-west-2:000000000000:slo/sim2real-probe-application-signals-slo-errors-a7ce4fa4' already exists."
$.Message actual:   'A resource with the same identifier already exists'

Message anatomy of the expected value: fixed text = "Slo with arn '" ... "' already exists." (trailing period included); variable part = the existing SLO's ARN, built from the request's partition/region/account and the Name member of the request (here region us-west-2, account 000000000000, Name sim2real-probe-application-signals-slo-errors-a7ce4fa4 — all per-run values of this recording, not requirements). The actual value contains no variable part at all and no ARN.

Model citation: CreateServiceLevelObjective POST /slo code 200; ConflictException errorKind client, httpError 409, required member Message, doc "This operation attempted to create a resource that already exists."

Replay summary for the run: 62 steps, 61 passed, 1 mismatched, score 98.4%, emulator_up true, bootstrap_signal false.

## Steps to Reproduce
Boot the emulator and point an application-signals client at it (the replayed fixture is application-signals-slo-error-paths, step task#5).

1. Pick an SLO Name N matching ^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$.
2. CreateServiceLevelObjective(Name=N, ...a valid RequestBasedSliConfig...) — it succeeds; keep the returned Slo.Arn.
3. Call CreateServiceLevelObjective again with the SAME Name=N.
4. Observe HTTP 409 with Error.Code == "ConflictException" (both correct) and Error.Message == "A resource with the same identifier already exists".
5. Expected per the recording: Message == "Slo with arn '<the ARN kept in step 2>' already exists." — the "Slo with arn '"/"' already exists." fixed text with the existing SLO's ARN interpolated.
6. Re-replay fixture application-signals-slo-error-paths step task#5 to confirm; also re-run the two behavioral checks named in the description (application-signals.slo-duplicate-name-conflict-rejected and application-signals.concurrent-create-slo-same-name-exactly-one-wins), since they assert the opposite wording and must not be left contradicting this step.

Cleanup: DeleteServiceLevelObjective(Id=<the Arn>).
