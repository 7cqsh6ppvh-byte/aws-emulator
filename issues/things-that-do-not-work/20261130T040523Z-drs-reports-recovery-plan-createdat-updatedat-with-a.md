Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-without-steps-execution-refusals
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-without-steps-execution-refusals
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|CreateRecoveryPlan|2xx->2xx|$.recoveryPlan.createdAt
Issue-Key: drs|CreateRecoveryPlan|2xx->2xx|$.recoveryPlan.updatedAt
Issue-Key: drs|GetRecoveryPlan|2xx->2xx|$.recoveryPlan.createdAt
Issue-Key: drs|GetRecoveryPlan|2xx->2xx|$.recoveryPlan.updatedAt
Issue-Commit: c61ce12cfd434ceb5c69b56599226c4276a9ba07

# drs reports recovery-plan createdAt/updatedAt with a 9-digit nanosecond fraction instead of the ISO-8601 precision DRS serves

> _Note: this issue was identified against the code base at commit `c61ce12cfd434ceb5c69b56599226c4276a9ba07`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRecoveryPlan

## Description
Cause 1 of 1 (two replay clusters, one root cause): every Recovery Plan timestamp this service renders carries a nine-digit (nanosecond) fractional-second field, which is not the shape the recorded DRS responses carry for these members. It surfaces on CreateRecoveryPlan (fixture drs-recovery-plan-without-steps-execution-refusals, step setup#1) and again on GetRecoveryPlan (same fixture, step task#2), because the read reports the string the create stored.

AWS: Smithy: RecoveryPlan$createdAt and RecoveryPlan$updatedAt (also RecoveryPlanSummary$createdAt/$updatedAt) target com.amazonaws.drs#ISO8601DatetimeString, @length min 19 / max 32, @pattern ^[1-9][0-9]*-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])T([0-1][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]+)?Z$ — a modelled STRING, documented as "The timestamp when the Recovery Plan was created/was last updated". The model leaves the fractional-second field optional and of unconstrained width, so the width itself is recorded behavior only: the corpus asserts these two members by SHAPE (the fixture's expected value is the marker '<shaped-not-asserted>', i.e. the recorded instant's form rather than its literal value), and the recorded DRS form is an RFC-3339 UTC instant whose fraction is at most milliseconds. Hypothesis: DRS, like the other AWS JSON services, renders ISO-8601 string timestamps with at most three fractional digits, which is why the recorded shape rejects a nine-digit fraction. The requirement is the FORM — date-time in UTC with a 'Z' suffix and a fraction no wider than milliseconds; the instant itself is a clock value and is not asserted.

Emulator: both members come back with a nine-digit fraction, e.g. a 30-character value of the form <YYYY-MM-DD>T<HH:MM:SS>.<9 digits>Z (the replayed step reported '2026-11-30T03:59:01.344695949Z' for both createdAt and updatedAt — the digits are this run's clock and are not the point; the nine-digit width is). The HTTP statuses are correct (201 for CreateRecoveryPlan, 200 for GetRecoveryPlan) and every other member of $.recoveryPlan matched, so the two diverging keys are exactly $.recoveryPlan.createdAt and $.recoveryPlan.updatedAt.

Why: these members are modelled as strings, so an SDK hands the text straight to application code instead of parsing it into a timestamp type. A client that reads them with the fixed-width millisecond ISO-8601 reader every real DRS response admits (strptime with %3f, a 24-character slice, java.time.Instant-style parsers configured for millis, or a schema validator pinned to the recorded form) fails to parse or silently truncates the emulated value, and a value echoed back into a comparison or a stored record no longer equals what the service would have produced. The divergence is deterministic: every plan the emulator mints and every later read of it is affected.

Fix: the drs service's timestamp rendering — the single place the stored strings are built, `iso8601` / its `FRACTION_DIGITS` constant and `now()` in the recovery-plan state module. The wire mappings (`RecoveryPlanRecord::to_wire` and `to_summary`) copy the stored string verbatim, so narrowing the rendered fraction there fixes CreateRecoveryPlan, GetRecoveryPlan, UpdateRecoveryPlan and ListRecoveryPlans together; nothing in the operation handlers needs to change.

Traces (examples of the one defect, both to be re-replayed): drs-recovery-plan-without-steps-execution-refusals#setup#1 (CreateRecoveryPlan, 201, keys $.recoveryPlan.createdAt,$.recoveryPlan.updatedAt) and drs-recovery-plan-without-steps-execution-refusals#task#2 (GetRecoveryPlan, 200, same two keys).

No open issue covers this: the open drs issues are the CreateRecoveryPlanStep and StartRecoveryPlanExecution 501 scaffold stubs and the CreateRecoveryPlan duplicate-name / client-token conflict issue (20261127T125708Z-drs-createrecoveryplan-accepts-a-duplicate-recovery-plan-name), none of which touch timestamp rendering.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200):

- Cluster 1 — fixture drs-recovery-plan-without-steps-execution-refusals, step setup#1, service drs, operation CreateRecoveryPlan, verdict mismatch, expected status 201 / actual 201. detail: "$.recoveryPlan.createdAt: value_mismatch (expected '<shaped-not-asserted>', got '2026-11-30T03:59:01.344695949Z')\n$.recoveryPlan.updatedAt: value_mismatch (expected '<shaped-not-asserted>', got '2026-11-30T03:59:01.344695949Z')". divergence_key: service=drs|CreateRecoveryPlan|status=201->201|keys=$.recoveryPlan.createdAt,$.recoveryPlan.updatedAt
- Cluster 2 — fixture drs-recovery-plan-without-steps-execution-refusals, step task#2, service drs, operation GetRecoveryPlan, verdict mismatch, expected status 200 / actual 200. detail: the same two keys, same nine-digit value, read back from the store. divergence_key: service=drs|GetRecoveryPlan|status=200->200|keys=$.recoveryPlan.createdAt,$.recoveryPlan.updatedAt

Expected shape (recorded): an ISO-8601 / RFC-3339 UTC date-time whose fractional-second field is at most 3 digits, e.g. 2026-11-30T03:59:01.344Z (24 chars) — the fixed text is the date-time layout and the trailing 'Z'; the digits are per-run clock values.
Actual shape: a nine-digit fraction, 30 chars, e.g. 2026-11-30T03:59:01.344695949Z.

Code grounding in the checkout: services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state/recovery_plans.rs line 232 `const FRACTION_DIGITS: usize = 9;` and `pub fn iso8601(...)` at lines 247-260, which formats `{seconds}.{fraction:0>FRACTION_DIGITS$}Z` from the reading's nanoseconds; `now()` (line 269) is what CreateRecoveryPlan stamps both members with (src/ops/create_recovery_plan.rs line 229), and `RecoveryPlanRecord::to_wire` (lines 119-129) copies the stored strings to the wire for both operations. Smithy: services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json — RecoveryPlan$createdAt/$updatedAt -> ISO8601DatetimeString (length 19..32, pattern with an unconstrained `(\.[0-9]+)?` fraction).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the corpus: replay_wire_corpus() — fixture drs-recovery-plan-without-steps-execution-refusals diverges at setup#1 (CreateRecoveryPlan) and task#2 (GetRecoveryPlan) on $.recoveryPlan.createdAt and $.recoveryPlan.updatedAt.
2. By hand: POST /CreateRecoveryPlan to the drs data listener with a SigV4 Authorization header scoped to any region and body {"name": "plan-under-test"}. The response is 201; read $.recoveryPlan.createdAt and $.recoveryPlan.updatedAt and count the digits after the '.' — the emulator writes 9, the recorded DRS form carries at most 3.
3. POST /GetRecoveryPlan with {"recoveryPlanArn": "<the recoveryPlanArn from step 2>"}. The 200 reports the same nine-digit values, confirming the divergence is in the stored rendering rather than in one handler.
4. The same rendering reaches RecoveryPlanSummary via ListRecoveryPlans and the updatedAt stamp of any later plan mutation, so check those members after the fix as well.
