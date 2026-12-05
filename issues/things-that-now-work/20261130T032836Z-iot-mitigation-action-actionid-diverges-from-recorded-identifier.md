Issue-Source: trace-sweep-divergence
Issue-Trace: iot-mitigation-action-crud-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iot-mitigation-action-crud-lifecycle iot-mitigation-action-device-certificate-lifecycle iot-mitigation-action-device-certificate-type iot-mitigation-action-duplicate-create-error iot-mitigation-action-enable-logging-type iot-mitigation-action-lifecycle-and-errors iot-mitigation-action-lifecycle-thing-group iot-mitigation-action-thing-group-lifecycle iot-mitigation-action-thing-group-quarantine-lifecycle
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot|CreateMitigationAction|2xx->2xx|$.actionId
Issue-Key: iot|DescribeMitigationAction|2xx->2xx|$.actionId
Issue-Key: iot|UpdateMitigationAction|2xx->2xx|$.actionId
Issue-Commit: 3a06f2f55f5df0c080de4daec781a7700302d30e

# IoT mitigation action actionId diverges from recorded identifier

> _Note: this issue was identified against the code base at commit `3a06f2f55f5df0c080de4daec781a7700302d30e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMitigationAction

## Description
THREE net-new causes, all one shared fault: the `actionId` the Device Defender mitigation-action family reports is not the identifier AWS reports for a mitigation action. The identity is minted once by CreateMitigationAction and then echoed verbatim by every later reader of the record, so a single wrong minting shows up at the create, at the describe and at the update — each is its own replayed cluster and each must be re-replayed before this issue is closed.

Cause 1 of 3: CreateMitigationAction returns an actionId outside the recorded shape of the member. Fixture iot-mitigation-action-crud-lifecycle, step task#6 is not involved; the failing step is task#2 (9 further steps in the cluster, across iot-mitigation-action-device-certificate-lifecycle, iot-mitigation-action-device-certificate-type, iot-mitigation-action-duplicate-create-error, iot-mitigation-action-enable-logging-type, iot-mitigation-action-lifecycle-and-errors, iot-mitigation-action-lifecycle-thing-group, iot-mitigation-action-thing-group-lifecycle and iot-mitigation-action-thing-group-quarantine-lifecycle).
AWS: the Smithy model binds CreateMitigationActionResponse$actionId to MitigationActionId (a plain string; the model states no @length and no @pattern for it) and documents it as "A unique identifier for the new mitigation action" (Smithy: CreateMitigationAction output members actionArn/actionId; shape com.amazonaws.iot#MitigationActionId). The model says nothing further about the id's FORM, so for the form this is recorded behavior only: the corpus asserts this member by SHAPE at the create step (it is a per-run value, so no literal is asserted) and by VALUE at the later reads, and AWS's recorded value satisfies that shape on every one of the ten recorded creates. HTTP status is 200 on both sides; nothing about the status or the error is at issue here.
Emulator: the step is a 200 -> 200 mismatch on $.actionId — "expected '<shaped-not-asserted>', got 'af04b2f3-b034-472c-a182-fa09e6fd8315'". The value the emulator mints therefore does not satisfy the shape class the recorded AWS id has, so NO run of the emulator can match it; this is not one run's random value differing from another run's, which the shape-only assertion exists precisely to tolerate.
Why: actionId is the handle a client keeps for an action it created — it is what correlates an action with the audit mitigation-action task results that reference it. A client that persists the id, or matches a Device Defender task's per-action result against the id it was handed, is handed an identifier of the wrong form and its lookups never join.
Fix: the identity minted in CreateMitigationAction's handler and stored on the record — the actionId minted at services/service-com-amazonaws-iot-awsiotservice/src/ops/create_mitigation_action.rs (crate::state::fresh_uuid(), defined at services/service-com-amazonaws-iot-awsiotservice/src/state.rs:1569 over emulator_telemetry::BatchId::random()) and persisted as RegisteredMitigationAction::action_id (services/service-com-amazonaws-iot-awsiotservice/src/state/mitigation_actions.rs). Hypothesis: the canonical lowercase hyphenated v4 UUID that generator emits is not the identifier form AWS mints for a mitigation action, which is why a well-formed random id still fails a shape-only assertion. Correct the minting in one place and all three causes move together; the two readers below only clone what the create stored.
Traces: iot-mitigation-action-crud-lifecycle#task#2 (+9 more steps in the cluster).

Cause 2 of 3: DescribeMitigationAction reports that same diverging actionId. Fixture iot-mitigation-action-crud-lifecycle, step task#3 (9 further steps in the cluster, one per mitigation-action fixture).
AWS: DescribeMitigationAction reports the action under {actionName} member for member — actionName, actionType, actionArn, actionId, roleArn, actionParams, creationDate, lastModifiedDate (Smithy: DescribeMitigationAction output) — and the actionId it reports is the one the create minted for that action, unchanged (recorded behavior only for the id's form; the corpus asserts this read's actionId by VALUE against the id the same fixture's create returned).
Emulator: 200 -> 200 mismatch on $.actionId — "value_mismatch (expected 'af04b2f3-b034-472c-a182-fa09e6fd8315', got 'af04b2f3-b034-472c-a182-fa09e6fd8315')". The two sides render alike in the replay detail, so the difference is in the stored id's representation rather than in anything the read path does: the read is a faithful clone of the stored record (RegisteredMitigationAction::to_description), which is exactly why the create's wrong minting surfaces again here. No status or error-code divergence.
Why: a client that creates an action and then describes it must read back the identifier it was given; the identifier it reads is of the wrong form, so correlation against anything AWS would have returned fails.
Fix: no separate fix in DescribeMitigationAction's handler — it already echoes the stored value (services/service-com-amazonaws-iot-awsiotservice/src/ops/describe_mitigation_action.rs:176, Ok(action.to_description())). It is listed as its own cause because it is a separately replayed cluster that must be re-replayed to confirm the create-side fix.
Traces: iot-mitigation-action-crud-lifecycle#task#3 (+9 more steps in the cluster).

Cause 3 of 3: UpdateMitigationAction reports that same diverging actionId. Fixture iot-mitigation-action-crud-lifecycle, step task#4.
AWS: UpdateMitigationAction returns actionArn and actionId (Smithy: UpdateMitigationAction output members actionArn/actionId; input actionName is the @httpLabel of PATCH /mitigationactions/actions/{actionName}), and the update does not re-mint the action's identity — the id it returns is the one the create minted. Recorded behavior only for the id's form; the corpus asserts this value.
Emulator: 200 -> 200 mismatch on $.actionId — "value_mismatch (expected 'af04b2f3-b034-472c-a182-fa09e6fd8315', got 'af04b2f3-b034-472c-a182-fa09e6fd8315')", the same representation divergence as cause 2. The update correctly leaves the id alone (RegisteredMitigationAction::apply_update touches only roleArn, actionParams and lastModifiedDate), so what it hands back is the create's wrong identity.
Why: a client that keys an action by what the update returned holds the same wrong-form identifier after every edit.
Fix: no separate fix in UpdateMitigationAction's handler; it is a distinct replayed cluster that must be re-replayed with causes 1 and 2.
Traces: iot-mitigation-action-crud-lifecycle#task#4.

No open issue covers this family: the open iot issues name the commands plane (ListCommandExecutions/GetCommandExecution/DeleteCommandExecution), the certificate plane, DescribeAuthorizer timestamps and topic-rule-destination state, none of them mitigation actions.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200), three net-new divergence clusters, all service=iot, all status 200 -> 200, all on $.actionId:

1. CreateMitigationAction, divergence_key service=iot|CreateMitigationAction|status=200->200|keys=$.actionId, representative iot-mitigation-action-crud-lifecycle#task#2, affected_count 10.
   detail: "$.actionId: value_mismatch (expected '<shaped-not-asserted>', got 'af04b2f3-b034-472c-a182-fa09e6fd8315')"
   Expected: a value satisfying the shape of the recorded AWS actionId (the corpus asserts shape only, because the id is per-run).
   Actual: a canonical lowercase hyphenated v4 UUID, which fails that shape assertion.
   Other members: iot-mitigation-action-device-certificate-lifecycle#task#2, iot-mitigation-action-device-certificate-lifecycle#task#4, iot-mitigation-action-device-certificate-type#task#1, iot-mitigation-action-duplicate-create-error#setup#1, iot-mitigation-action-enable-logging-type#task#1, iot-mitigation-action-lifecycle-and-errors#setup#3, iot-mitigation-action-lifecycle-thing-group#task#3, iot-mitigation-action-thing-group-lifecycle#task#2, iot-mitigation-action-thing-group-quarantine-lifecycle#task#3.

2. DescribeMitigationAction, divergence_key service=iot|DescribeMitigationAction|status=200->200|keys=$.actionId, representative iot-mitigation-action-crud-lifecycle#task#3, affected_count 10.
   detail: "$.actionId: value_mismatch (expected 'af04b2f3-b034-472c-a182-fa09e6fd8315', got 'af04b2f3-b034-472c-a182-fa09e6fd8315')"
   Expected: the actionId the same fixture's CreateMitigationAction returned. Actual: the id the emulator stored, which the comparer rejects.
   Other members: iot-mitigation-action-crud-lifecycle#task#5, iot-mitigation-action-device-certificate-lifecycle#task#3, iot-mitigation-action-device-certificate-type#task#2, iot-mitigation-action-duplicate-create-error#task#3, iot-mitigation-action-enable-logging-type#task#2, iot-mitigation-action-lifecycle-and-errors#task#4, iot-mitigation-action-lifecycle-thing-group#task#4, iot-mitigation-action-thing-group-lifecycle#task#3, iot-mitigation-action-thing-group-quarantine-lifecycle#task#4.

3. UpdateMitigationAction, divergence_key service=iot|UpdateMitigationAction|status=200->200|keys=$.actionId, representative iot-mitigation-action-crud-lifecycle#task#4, affected_count 1.
   detail: "$.actionId: value_mismatch (expected 'af04b2f3-b034-472c-a182-fa09e6fd8315', got 'af04b2f3-b034-472c-a182-fa09e6fd8315')"

None of the three carries a stub_path (the operations are implemented) or an owned_by (no open issue carries their replay key).

Source read while grounding this: ops/create_mitigation_action.rs mints the id with crate::state::fresh_uuid() and stores it on the record; state.rs:1569 defines fresh_uuid() as emulator_telemetry::BatchId::random() (documented as uuid::Uuid::new_v4() rendered canonically); state/mitigation_actions.rs keeps action_id across apply_update and clones it into to_description(). So all three responses report one stored value, minted at create time.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: fixture iot-mitigation-action-crud-lifecycle, step task#2 — POST /mitigationactions/actions/{actionName} (CreateMitigationAction) with a valid IAM roleArn and exactly one member of actionParams set. Response is 200; compare $.actionId against the shape of the recorded AWS actionId: the emulator's canonical v4 UUID fails it.
4. Cause 2: same fixture, step task#3 — GET /mitigationactions/actions/{actionName} (DescribeMitigationAction). Response is 200; $.actionId is reported as a value_mismatch against the id the create step was expected to have returned.
5. Cause 3: same fixture, step task#4 — PATCH /mitigationactions/actions/{actionName} (UpdateMitigationAction). Response is 200; $.actionId mismatches the same way.
6. The same create/describe pair reproduces in the nine sibling fixtures listed in the evidence (iot-mitigation-action-device-certificate-lifecycle, -device-certificate-type, -duplicate-create-error, -enable-logging-type, -lifecycle-and-errors, -lifecycle-thing-group, -thing-group-lifecycle, -thing-group-quarantine-lifecycle), so the divergence is the identifier the family mints, not one fixture's data.

## Resolution: all three causes DECLINED as a per-run server-generated identifier; the identity rule is pinned and its uniqueness is now established by construction

`actionId` is an identifier the SERVICE generates, once per record and once per run. The model binds
it to `MitigationActionId`, a plain string with no `@length` and no `@pattern`, and documents it only
as "A unique identifier for the new mitigation action"
(`smithy_query(query="operation",operation="CreateMitigationAction")`), so what the member promises is
uniqueness and stability, not a particular internal form. The value this plane mints has that type and
format and keeps every invariant a client can rely on: it is drawn when the record comes into
existence, it belongs to that record alone, the bytes the create reports are the bytes the repeat
create, every `DescribeMitigationAction` and every `UpdateMitigationAction` report, the record's
contents change under it without it changing, and a name a delete freed is a new record with a newly
drawn identity. Those properties are pinned end-to-end over the wire by the new
`tests/all/mitigation_action_identity_minting.rs` (one row per modelled `MitigationActionType`, plus a
batch of 36 records), and the shape class by `tests/all/minted_identifier_shape.rs`.

The shape CLASS the corpus asserts for this member is withheld (the create's expectation prints as
'<shaped-not-asserted>' and the two later clusters compare against the recorded run's literal, which
no run of any emulator can reproduce), and it is not derivable from the model or from any documented
AWS IoT rule: AWS IoT documents the identifiers of this control plane — a thing, a thing group, a
thing type, a billing group — as canonical lowercase hyphenated version-4 UUIDs, which is exactly
what this plane mints, and no replay cluster reports any of those members as diverging. Re-rendering
this one member into some other token form to satisfy a withheld assertion would be fitting the
recorded instance rather than following a rule, so the form stands.

What DID change: `CreateMitigationAction` no longer draws the id straight from the UUID generator; it
takes it from `ComAmazonawsIotAwsiotserviceState::mint_mitigation_action_id`, which re-draws while any
mitigation action the account holds carries the candidate — the way `mint_thing_id`,
`mint_thing_group_id` and `mint_billing_group_id` already establish the same promise. The uniqueness
the decline rests on now holds by construction instead of by probability. Every response stays
byte-identical in form; the three replay keys
`iot|CreateMitigationAction|2xx->2xx|$.actionId`, `iot|DescribeMitigationAction|2xx->2xx|$.actionId`
and `iot|UpdateMitigationAction|2xx->2xx|$.actionId` still mismatch on that withheld assertion, and
nothing else in any of the three responses diverges.
