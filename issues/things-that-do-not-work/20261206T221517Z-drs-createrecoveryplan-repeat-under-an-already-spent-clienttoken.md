Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|CreateRecoveryPlan|2xx->2xx|$.recoveryPlan.recoveryPlanArn
Issue-Commit: 58afcbb1ae52f224cb329095d6cf940423a595d8

# drs: CreateRecoveryPlan repeat under an already-spent clientToken mints a second plan instead of reporting the plan that token already created

> _Note: this issue was identified against the code base at commit `58afcbb1ae52f224cb329095d6cf940423a595d8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRecoveryPlan

## Description
Cause 1 of 1: a CreateRecoveryPlan call that repeats a create already made earlier in the same session is answered with a NEWLY minted Recovery Plan instead of the plan the first create produced.

AWS: Smithy (com.amazonaws.drs#CreateRecoveryPlan): input member `clientToken` targets `ClientIdempotencyToken` (@idempotencyToken, @length 0..64); output member `recoveryPlan` is required and `RecoveryPlan$recoveryPlanArn` is required, targeting `StrictDRSARN` (@length 20..2048, @pattern ^arn:aws(-[a-z0-9]+)*:drs:[a-z0-9-]+:[0-9]{12}:[a-zA-Z0-9_/.-]+$); the operation's modelled errors include ConflictException (HTTP 409) and the modelled success status is 201. Recorded behavior: in the replayed fixture, two CreateRecoveryPlan steps in one session are both recorded as HTTP 201, and the SECOND one's `$.recoveryPlan.recoveryPlanArn` is the SAME Recovery Plan ARN the first step reported — the recording's expectation for this step is the ARN already established earlier in the fixture (the corpus carries it as the bound `{{recovery_plan_arn}}` value), not a new one. So on AWS the repeated create resolves to the plan that already exists and reports that plan's ARN, name, description, status and timestamps; it does not create a second plan.

Emulator: the step answers HTTP 201 (status matches) but reports a different, freshly minted plan: `$.recoveryPlan.recoveryPlanArn` came back as a brand-new `recovery-plan/plan-<new id>` ARN rather than the ARN of the plan already created in that session. The emulator therefore holds TWO plans where AWS holds one. Hypothesis for the mechanism: the repeat-detection reading in `ComAmazonawsDrsElasticdisasterrecoveryserviceState::recovery_plan_created_with` (region-scoped, matched on the stored `TokenedCreate.token`) did not match the repeated request, so the handler fell through to minting a new id/ARN; it did not take the ConflictException branch either, since the response was a 201 with a plan body. Only the identity of the reported plan diverges — the response shape, the status code and every other member are well-formed.

Why: a client that retries CreateRecoveryPlan (which is exactly what the @idempotencyToken member exists for — SDK retries, at-least-once workflow runners, CI reruns) gets a duplicate Recovery Plan per retry against the emulator instead of the single plan AWS returns. The retry's response carries an ARN the caller has never seen, so any handle the caller already stored now addresses one of two divergent plans: tags, steps and updates applied before the retry are invisible on the plan the retry reports, DeleteRecoveryPlan removes only one of the duplicates, and ListRecoveryPlans shows an extra plan. Name-uniqueness logic also behaves inconsistently: the duplicate exists under a name the emulator otherwise refuses with a 409.

Fix: the idempotency path of the CreateRecoveryPlan handler and the state reading it depends on — the repeat lookup must recognise the repeated create and return the stored plan (its existing ARN and timestamps) rather than minting a new id/ARN. File and line citations are under Traces.

Traces: drs-recovery-plan-lifecycle-and-tag-round-trip#task#1 (CreateRecoveryPlan, expected 201 / actual 201, `$.recoveryPlan.recoveryPlanArn` value_mismatch). Relevant code: services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/ops/create_recovery_plan.rs lines 197-220 (clientToken repeat handling) and lines 255-288 (id/ARN minting); services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state/recovery_plans.rs lines 295-307 (`recovery_plan_created_with`) and lines 188-193 (`arn`). No open issue covers drs CreateRecoveryPlan; the only other drs mention among open issues is the service-quotas default-quota catalog issue (20261204T230443Z-service-quotas-default-quota-catalog-group-q-dataexchange.md), which is a different service and a different fault.

## Evidence
Replay step drs-recovery-plan-lifecycle-and-tag-round-trip#task#1, operation CreateRecoveryPlan, verdict mismatch.

Expected (recording): HTTP 201 with $.recoveryPlan.recoveryPlanArn equal to the Recovery Plan ARN already established earlier in the same fixture (the corpus's bound `{{recovery_plan_arn}}`) — i.e. the repeated create reports the plan that already exists.
Actual (emulator): HTTP 201 with $.recoveryPlan.recoveryPlanArn = 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-peBVYKFYrbQzNWkx6' — a second, newly minted plan.

The requirement is structural, not literal: the partition/region/account and the 17-character plan id in that ARN are environment- and run-specific (the account is the emulator's 000000000000 and the id is drawn at mint time). What must hold is that the repeated create reports the SAME recoveryPlanArn as the create it repeats, with that plan's stored name, description, status, createdAt and updatedAt — and that no second plan is added to the store. Divergence key: service=drs|CreateRecoveryPlan|status=201->201|keys=$.recoveryPlan.recoveryPlanArn.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1); fixture drs-recovery-plan-lifecycle-and-tag-round-trip, step task#1 reports the mismatch.
2. Equivalently, by hand against the drs endpoint: POST /CreateRecoveryPlan with a body naming `name` and a fixed `clientToken` (e.g. {"name":"plan-roundtrip","clientToken":"tok-1","tags":{}}); note the 201 response's $.recoveryPlan.recoveryPlanArn.
3. POST /CreateRecoveryPlan again with the IDENTICAL body (same clientToken, same name, same description, same tags), signed for the same region.
4. AWS answers 201 reporting the plan created in step 2 — the same recoveryPlanArn, createdAt and updatedAt. The emulator answers 201 with a different, newly minted recovery-plan ARN.
5. Confirm the duplicate with ListRecoveryPlans: the emulator lists two plans (and GetRecoveryPlan on the first ARN still succeeds, so the retry's ARN addresses a divergent second plan).
