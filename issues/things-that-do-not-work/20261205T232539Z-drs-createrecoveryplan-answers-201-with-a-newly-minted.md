Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-lifecycle-and-tag-round-trip
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|CreateRecoveryPlan|2xx->2xx|$.recoveryPlan.recoveryPlanArn
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# drs CreateRecoveryPlan answers 201 with a newly minted plan ARN instead of the plan the round trip already holds

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRecoveryPlan

## Description
One net-new root cause in drs CreateRecoveryPlan: the 201 body reports a plan ARN that is not the ARN the fixture's round trip already resolves for that plan. The status (201) and every other member of $.recoveryPlan match; the only diverging key is $.recoveryPlan.recoveryPlanArn, the plan's identity.

Cause 1 of 1: a CreateRecoveryPlan that the recorded service answered with the plan the round trip already holds is answered by the emulator with a freshly minted plan (new recoveryPlanID, new ARN).

AWS: Smithy (services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json) — CreateRecoveryPlan is POST /CreateRecoveryPlan with success code 201 and required output member recoveryPlan (RecoveryPlan). RecoveryPlan$recoveryPlanArn is @required and targets com.amazonaws.drs#StrictDRSARN (@length 20..2048, @pattern ^arn:aws(-[a-z0-9]+)*:drs:[a-z0-9-]+:[0-9]{12}:[a-zA-Z0-9_/.-]+$), documented "The ARN of the Recovery Plan."; the resource part follows the recovery-plan/{recoveryPlanID} template, with RecoveryPlanID @length 22..64 @pattern ^plan-[0-9a-zA-Z]{17,59}$. Input clientToken targets ClientIdempotencyToken (@idempotencyToken, @length 0..64), documented "A unique string provided to ensure request idempotency."; the operation's modelled errors include ConflictException (client, httpError 409) and ValidationException (client, 400). GetRecoveryPlanRequest$recoveryPlanArn is the SAME StrictDRSARN and the tagging route addresses a plan by that ARN alone (TagResource POST /tags/{resourceArn}, ListTagsForResource GET /tags/{resourceArn}, UntagResource DELETE /tags/{resourceArn}), so this one member is the handle every later step of a lifecycle-and-tag round trip uses. Beyond the ARN's form the model does not state WHICH ARN a given create must report — recorded behavior only: the corpus asserts no literal here, it asserts this member against the fixture's recovery_plan_arn correlation variable, and that variable is ALREADY BOUND when this step runs (the replay reports the expectation as the unresolved template '{{recovery_plan_arn}}' and the later steps of the same fixture, which address the plan by that binding, all pass). The requirement is therefore: a create that repeats a request the service has already served reports THAT plan's ARN — AWS mints one opaque recoveryPlanID per plan and a repeat of an idempotent create answers with the plan the token already minted, rather than minting a second plan beside it.

Emulator: the step answers 201 and reports $.recoveryPlan.recoveryPlanArn = a newly minted ARN (this run: 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-CTjrUVQb5jWlSt1wB'), so the replay records "$.recoveryPlan.recoveryPlanArn: value_mismatch (expected '{{recovery_plan_arn}}', got 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-CTjrUVQb5jWlSt1wB')". In that literal the region is this run's SigV4 credential scope, the account is the emulator's canned account and the id suffix is a value drawn at this call; none of those per-run values is the requirement — the requirement is that the ARN be the one the round trip holds for this plan. Because the fixture's remaining steps (the tagging round trip and the plan reads) pass against the binding made before this step, the emulator demonstrably DOES hold a plan under that earlier ARN: this create put a SECOND plan next to it instead of reporting it.

Hypothesis (the fixture bodies are not in the checkout, so the request that reaches this handler cannot be read here): the handler's idempotent-repeat path does not recognize this create as a repeat, and falls through to the mint. src/ops/create_recovery_plan.rs lines 197-220 read clientToken (empty token filtered out as "no token"), look it up with store.recovery_plan_created_with(&region, token), refuse with ConflictException when the stored TokenedCreate differs, and otherwise report the stored plan; src/state/recovery_plans.rs lines 295-307 only consider plans whose OWN ARN carries the request's region (arn_region) and whose stored token matches, and src/state.rs lines 485-490 derive that region from the SigV4 credential scope (falling back to DEFAULT_REGION). A repeat whose region resolves differently from the region baked into the earlier create's ARN, or one whose earlier create carried no token, finds nothing there and reaches the mint at lines 258-284, which answers 201 with a brand-new ARN. The name key check at lines 227-232 cannot catch it either: it refuses only a name a live plan of the SAME region already holds, which is why the outcome here is a 201 with a second plan rather than the modelled ConflictException.

Why: recoveryPlanArn is a recovery plan's only handle. A client that creates a plan and then tags it, reads it, updates it or deletes it carries this exact string into the next call, so a create that reports an ARN other than the plan the service resolves for that request leaves the client holding two plans where it asked for one: the follow-up TagResource/GetRecoveryPlan/UpdateRecoveryPlan/DeleteRecoveryPlan addresses whichever ARN it kept, the other plan is invisible to it but still occupies the account's plan quota, and a retried create (every AWS SDK retries, which is what @idempotencyToken exists for) silently multiplies plans instead of being absorbed. Clients written against AWS's idempotency guarantee therefore behave differently against the emulator.

Fix: CreateRecoveryPlan's handler and the state lookups it rests on — services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/ops/create_recovery_plan.rs (the clientToken replay branch, the name key check, then the mint-and-insert that composes the reported ARN) together with ComAmazonawsDrsElasticdisasterrecoveryserviceState::recovery_plan_created_with and recovery_plans::arn / arn_region in src/state/recovery_plans.rs, which is the one place a plan's identity is composed and the one place a repeat is recognized. The serializer is not involved: RecoveryPlanRecord::to_wire (src/state/recovery_plans.rs lines 158-168) copies the stored arn verbatim, so whatever this handler stores or picks is also what the 201, GetRecoveryPlan, ListRecoveryPlans and the tagging route report.

No error code or message is in play on this step: both sides answer 201, so the divergence is confined to this one output member.

Relation to existing issues: no OPEN issue covers this member. The one open drs issue, 20261203T102157Z-drs-startrecoveryplanexecution-truncates-the-no-steps-validationexception-message.md, is about StartRecoveryPlanExecution's message text. The resolved issue 20261201T002451Z-drs-createrecoveryplan-reports-a-recoveryplanarn-that-diverges-from.md named the same replay cluster but attributed it to a counter-constant id ('plan-10000000000000000'); that cause is gone — src/state.rs lines 447-478 now draw an ascending per-plan id, and the actual value this run is a drawn id — yet the cluster persists, so a resolved issue does not cover it and the remaining defect is WHICH plan the create reports, not how its id is rendered.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up true; "/__admin/health answered 200 and the :44749 data listener accepts"); 140 steps total, 108 passed, 32 mismatched, 1 divergence cluster, score 77.1%.

The cluster (net-new: stub_path empty, owned_by empty), verbatim:
- fixture_id: drs-recovery-plan-lifecycle-and-tag-round-trip
- step_key: task#1 (index 1)
- service: drs, operation: CreateRecoveryPlan, verdict: mismatch
- expected_status: 201, actual_status: 201
- detail: "$.recoveryPlan.recoveryPlanArn: value_mismatch (expected '{{recovery_plan_arn}}', got 'arn:aws:drs:us-west-2:000000000000:recovery-plan/plan-CTjrUVQb5jWlSt1wB')"
- divergence_key: service=drs|CreateRecoveryPlan|status=201->201|keys=$.recoveryPlan.recoveryPlanArn
- affected: ["drs-recovery-plan-lifecycle-and-tag-round-trip#task#1"], affected_count: 1

Expected: the value bound to the fixture's recovery_plan_arn correlation variable — i.e. the ARN the rest of this round trip resolves for this plan, of the modelled form arn:aws[-<partition-suffix>]:drs:<region>:<12-digit account>:recovery-plan/plan-<17..59 chars of [0-9a-zA-Z]>. The fixed part of the requirement is the ARN layout, the recovery-plan/ resource prefix and the IDENTITY (same plan as the round trip holds); the region, the account and the plan id are per-run values, which is exactly why the corpus asserts this member through a variable rather than a literal.
Actual: a newly minted ARN — pattern-valid and per-plan, but a second plan's ARN rather than the one the step's expectation resolves to. The quoted string's region (us-west-2), account (000000000000) and id (plan-CTjrUVQb5jWlSt1wB) are this run's values and are not part of the requirement.

That the emulator holds the plan under the EARLIER ARN is visible in the same replay: this fixture's other steps — the tagging round trip (TagResource / ListTagsForResource / UntagResource on /tags/{resourceArn}) and the plan reads — all pass against the recovery_plan_arn binding, and no step of this fixture is blocked or errored (steps_blocked 0, steps_errored 0).

Code grounding in the checkout:
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/ops/create_recovery_plan.rs lines 197-220: the clientToken replay branch (empty token read as no token; lookup by token within the request's region; ConflictException when the stored TokenedCreate differs; otherwise the stored plan is reported).
- Same file lines 227-232: the name key refusal, scoped to live plans of the same region only.
- Same file lines 258-284: the fall-through that mints id -> arn and reports the stored record.
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state/recovery_plans.rs lines 191-204 (arn, arn_region), 265-307 (recovery_plan, recovery_plan_named, recovery_plan_created_with), 158-168 (to_wire).
- services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/src/state.rs lines 447-478 (next_id / next_id_value: a drawn, ascending per-plan id) and 485-490 (request_region from the SigV4 credential scope, else DEFAULT_REGION).
- Model: smithy_query(query="operation", operation="CreateRecoveryPlan"), query="shape" shape="RecoveryPlan,RecoveryPlanID,StrictDRSARN" and query="doc" shape="CreateRecoveryPlanRequest" member="clientToken" on services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the corpus: replay_wire_corpus(). Fixture drs-recovery-plan-lifecycle-and-tag-round-trip diverges at step task#1 (CreateRecoveryPlan, expected 201 / actual 201) on $.recoveryPlan.recoveryPlanArn and on no other member; every other step of that fixture passes.
2. By hand against a freshly booted emulator, exercise the repeat path the fixture's round trip relies on. POST /CreateRecoveryPlan to the drs data listener with a SigV4 Authorization header and body {"name": "plan-under-test", "clientToken": "t1"}; keep $.recoveryPlan.recoveryPlanArn from the 201.
3. Repeat the IDENTICAL request (same body, same signed region). The 201 must report the ARN from step 2 — the same plan — and must not mint a second plan.
4. Repeat it again with the same clientToken but signed for a DIFFERENT region, and again with the same clientToken after the first create carried none, and again with a name no live plan holds: in each case check whether the 201 reports an existing plan's ARN or a newly minted one, and confirm with POST /ListRecoveryPlans that the store holds exactly as many plans as distinct creates were asked for.
5. Carry the ARN the create reported into the rest of the round trip — POST /tags/{resourceArn}, GET /tags/{resourceArn}, POST /GetRecoveryPlan {"recoveryPlanArn": "<that ARN>"} — and confirm each step resolves the SAME plan the create reported. Any step that has to use a different ARN than the create reported is the divergence this issue is about.
6. Re-replay drs-recovery-plan-lifecycle-and-tag-round-trip#task#1 to confirm the fix.
