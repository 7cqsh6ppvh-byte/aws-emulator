Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|CreateRecoveryPlan|2xx->2xx|$.recoveryPlan.recoveryPlanArn
Issue-Commit: 59e16e3c78e062ed800b2244dada77b1a8f604fb

# drs CreateRecoveryPlan reports a recoveryPlanArn that diverges from the plan ARN the fixture's round trip addresses the plan by

> _Note: this issue was identified against the code base at commit `59e16e3c78e062ed800b2244dada77b1a8f604fb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRecoveryPlan

## Description
Cause 1 of 1: the only member of the CreateRecoveryPlan 201 body that diverges on this step is $.recoveryPlan.recoveryPlanArn — the plan's identity. The status (201) and every other member of $.recoveryPlan matched, and this fixture's timestamps are not what diverges here (the nine-digit-fraction defect is a separate, already-open issue, see below).

AWS: Smithy (services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json) — CreateRecoveryPlan returns 201 with required output member recoveryPlan (RecoveryPlan); RecoveryPlan$recoveryPlanArn is required, targets com.amazonaws.drs#StrictDRSARN, @length 20..2048, @pattern ^arn:aws(-[a-z0-9]+)*:drs:[a-z0-9-]+:[0-9]{12}:[a-zA-Z0-9_/.-]+$, documented "The ARN of the Recovery Plan."; the resource part follows the RecoveryPlanResource ARN template recovery-plan/{recoveryPlanID}, with RecoveryPlanID @length 22..64 @pattern ^plan-[0-9a-zA-Z]{17,59}$. GetRecoveryPlanRequest$recoveryPlanArn is the SAME StrictDRSARN, and the tagging route addresses a plan by that ARN alone (TagResource POST /tags/{resourceArn}, ListTagsForResource GET /tags/{resourceArn}, UntagResource DELETE /tags/{resourceArn}), so this one member is the handle every later step of a lifecycle-and-tag round trip uses. Beyond the ARN's form the model says nothing about which ARN a given create must report: recorded behavior only — the corpus does not assert a literal here, it binds this member to the fixture's recovery_plan_arn correlation variable, i.e. the requirement is that the ARN the create reports is the SAME ARN the rest of the round trip resolves for this plan (AWS mints one opaque, per-plan recoveryPlanID and reports exactly that plan's ARN, whether the call minted the plan or replayed an idempotent create).

Emulator: the step answers 201 but reports $.recoveryPlan.recoveryPlanArn = arn:aws:drs:<region>:<account>:recovery-plan/plan-10000000000000000 where the fixture's expectation for that member is its recovery_plan_arn binding, so the replay records "$.recoveryPlan.recoveryPlanArn: value_mismatch (expected '{{recovery_plan_arn}}', got 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-10000000000000000')" (the region and account in that literal are this run's SigV4 scope and the emulator's canned account and are NOT the requirement; the resource part is). That resource part is not an opaque per-plan id: crate::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState::next_id (src/state.rs lines 353-376) renders BASE + id_counter * STRIDE with BASE = 62^16 in base 62, so the FIRST id any DRS service state mints is the constant "plan-10000000000000000" — 1 followed by sixteen filler zeroes — contradicting that function's own doc-comment claim that BASE keeps "every character significant (never a run of filler zeroes)". id_counter starts at 0 on every boot and is shared by every resource kind of this service, so the first recovery plan of a run always carries that same id, and recovery_plans::arn (src/state/recovery_plans.rs lines 152-154) wraps it into the ARN the create reports and every later step must then use. Hypothesis (label it as such — the fixture bodies are not in the checkout): the step's expectation resolves to the ARN the round trip already holds for this plan, and the create reports a freshly minted counter-0 ARN instead of that plan's ARN — either because the create mints where the recorded service reported an existing plan (the clientToken replay path at src/ops/create_recovery_plan.rs lines 184-202, which matches on the token alone), or because the ARN this handler composes is not the identity the plan is addressable by for the remaining steps.

Why: recoveryPlanArn is the plan's only handle. A client that creates a plan and then tags it, reads it, updates it or deletes it carries this exact string into the next call, so an ARN that is not the one the service resolves for that plan makes the whole round trip inconsistent: the follow-up GetRecoveryPlan/TagResource either addresses another plan or is refused 404 ResourceNotFoundException. Because the id is a deterministic function of a counter that restarts at 0, the first plan of every boot — and of every independently-stated run — reports an identical ARN, so a client (or a stored record, or a cross-run comparison) cannot tell two distinct plans apart, which an opaque AWS recoveryPlanID always permits.

Fix: CreateRecoveryPlan's handler and the state that mints what it reports — services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/ops/create_recovery_plan.rs (the clientToken replay lookup, then the mint-and-insert that composes the reported ARN) together with next_id in src/state.rs and recovery_plans::arn in src/state/recovery_plans.rs, which are the one place a plan's id and ARN are composed. Nothing in the serializer is involved: the member is carried verbatim by RecoveryPlanRecord::to_wire, so whatever the create stores is also what GetRecoveryPlan/ListRecoveryPlans and the tagging route report.

Traces: drs-recovery-plan-lifecycle-and-tag-round-trip#task#1 (CreateRecoveryPlan, expected 201 / actual 201, diverging key $.recoveryPlan.recoveryPlanArn; divergence_key service=drs|CreateRecoveryPlan|status=201->201|keys=$.recoveryPlan.recoveryPlanArn, affected_count 1).

No open issue covers this member. The open drs issues are: 20261130T040523Z-drs-reports-recovery-plan-createdat-updatedat-with-a.md (createdAt/updatedAt fraction width — it owns the other two replay clusters of this corpus run and does not touch the ARN), 20261127T125708Z-drs-createrecoveryplan-accepts-a-duplicate-recovery-plan-name.md (behavioral: missing ConflictException for a duplicate name and for a clientToken reused with different parameters — it is about refusals this handler never makes, not about which ARN an accepted create reports), 20261117T165722Z-drs-createrecoveryplanstep-is-a-501-scaffold-stub-so.md and 20261127T125708Z-drs-startrecoveryplanexecution-stub.md (501 scaffold stubs for other operations).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up true; "/__admin/health answered 200 and the :36601 data listener accepts"); 140 steps, 86 passed, 3 divergence clusters, score 61.4%.

Cluster (net-new, stub_path empty, owned_by empty):
- fixture_id: drs-recovery-plan-lifecycle-and-tag-round-trip
- step_key: task#1
- service: drs, operation: CreateRecoveryPlan, verdict: mismatch
- expected_status 201 / actual_status 201 (the status is correct)
- detail: "$.recoveryPlan.recoveryPlanArn: value_mismatch (expected '{{recovery_plan_arn}}', got 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-10000000000000000')"
- divergence_key: service=drs|CreateRecoveryPlan|status=201->201|keys=$.recoveryPlan.recoveryPlanArn
- affected: ["drs-recovery-plan-lifecycle-and-tag-round-trip#task#1"], affected_count 1

Expected: the value bound to the fixture's recovery_plan_arn correlation variable — i.e. an ARN of the modelled form arn:aws[-<partition-suffix>]:drs:<region>:<12-digit account>:recovery-plan/plan-<17..59 [0-9a-zA-Z]> that is the SAME ARN the rest of the round trip resolves for this plan. The fixed text of the requirement is the ARN layout and the recovery-plan/ resource prefix; the region, account and plan id are per-run values and are not asserted literally, which is exactly why the corpus asserts this member through a variable.
Actual: arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-10000000000000000 — pattern-valid, but its resource id is the constant first value of the service's id counter rather than a per-plan id, and it is not the ARN the step's expectation resolves to.

No error code or error message is in play on this step: both sides are 201, so the divergence is confined to the one output member.

Code grounding in the checkout:
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state.rs lines 345-376: next_id renders BASE + id_counter * STRIDE (BASE = 62^16, STRIDE = 1_000_000_007) over ID_ALPHABET; for id_counter == 0 the 17-character suffix is "10000000000000000". id_counter is a plain u64 on the service state (line 63), zero on every boot, shared across all resource kinds.
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state/recovery_plans.rs lines 28-39 and 149-154: ID_PREFIX "plan", ARN_RESOURCE_PREFIX "recovery-plan/", arn(region, id) -> engine::emulator_arn("drs", region, "recovery-plan/<id>").
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/ops/create_recovery_plan.rs lines 184-256: the clientToken hit returns the stored plan verbatim (token-only match, no parameter comparison), otherwise the handler mints id -> arn and reports the stored record; src/state/recovery_plans.rs lines 119-129 (to_wire) copies the stored arn to the wire for every plan-reporting operation.
- Model: smithy_query(query="operation", operation="CreateRecoveryPlan,GetRecoveryPlan") and query="shape", shape="RecoveryPlan,RecoveryPlanID,StrictDRSARN" on services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the corpus: replay_wire_corpus(). Fixture drs-recovery-plan-lifecycle-and-tag-round-trip diverges at step task#1 (CreateRecoveryPlan, 201 vs 201) on $.recoveryPlan.recoveryPlanArn, and on no other member of that body.
2. By hand, against a freshly booted emulator: POST /CreateRecoveryPlan to the drs data listener with a SigV4 Authorization header (any region) and body {"name": "plan-under-test"}. The 201 reports $.recoveryPlan.recoveryPlanArn = arn:aws:drs:<signed region>:<account>:recovery-plan/plan-10000000000000000 — the same resource id on every boot, because it is id_counter 0 rendered by next_id.
3. Restart the emulator and repeat step 2 with a DIFFERENT name: the ARN reported is byte-identical to the previous run's, so two distinct plans are indistinguishable by their ARNs. AWS mints a distinct opaque recoveryPlanID per plan.
4. Carry the ARN from step 2 into the round trip the fixture performs — POST /tags/{resourceArn} (TagResource), GET /tags/{resourceArn} (ListTagsForResource), POST /GetRecoveryPlan {"recoveryPlanArn": "<that ARN>"} — and confirm each step resolves the SAME plan the create reported; any step that has to use a different ARN than the create reported is the divergence this issue is about.
5. Also exercise the idempotent path, since it is the other way the reported ARN can disagree with the plan the round trip holds: POST /CreateRecoveryPlan {"name": "a", "clientToken": "t1"}, then POST /CreateRecoveryPlan {"name": "a", "clientToken": "t1"} again, and check the second 201 reports the FIRST plan's recoveryPlanArn rather than a newly minted counter value.
6. Re-replay drs-recovery-plan-lifecycle-and-tag-round-trip#task#1 to confirm the fix.
