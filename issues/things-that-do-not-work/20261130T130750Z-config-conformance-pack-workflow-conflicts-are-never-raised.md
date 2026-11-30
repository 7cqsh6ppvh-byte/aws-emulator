Issue-Source: trace-sweep-divergence
Issue-Trace: config-conformance-pack-put-conflict
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: config-conformance-pack-put-conflict
Issue-Shape-Id: com.amazonaws.configservice#StarlingDoveService
Issue-Key: config|PutConformancePack|4xx->2xx|$.__type
Issue-Key: config|PutConformancePack|4xx->2xx|$.message
Issue-Key: config|PutConformancePack|4xx->2xx|status
Issue-Key: config|DeleteConformancePack|4xx->2xx|$
Issue-Key: config|DeleteConformancePack|4xx->2xx|status
Issue-Key: config|DescribeConformancePackStatus|2xx->2xx|$
Issue-Key: config|DeleteConformancePack|2xx->4xx|status
Issue-Related: 20261130T130750Z-config-conformance-pack-deployment-status-diverges-custom-packs.md
Issue-Commit: 4a58c7a19e465dad5d79c953c3ebeb84385bfe3b

# config conformance pack workflow conflicts are never raised, so an in-progress pack is overwritten and deleted

> _Note: this issue was identified against the code base at commit `4a58c7a19e465dad5d79c953c3ebeb84385bfe3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutConformancePack

## Description
Four net-new causes, all in fixture config-conformance-pack-put-conflict, with one shared fault: the emulator has no conformance-pack workflow-in-progress state, so the ResourceInUseException gate that AWS applies to PutConformancePack and DeleteConformancePack while a pack's create/update/delete workflow is running never fires. The last two causes are what that missing gate leaves behind: the pack is destroyed by a delete AWS would have refused.

Cause 1 of 4: PutConformancePack on a pack whose create workflow is in progress is accepted (fixture config-conformance-pack-put-conflict, step task#2).
AWS: PutConformancePack models ResourceInUseException (client error, HTTP 400), documented as "For PutConformancePack and PutOrganizationConformancePack, a conformance pack creation, update, and deletion is in progress. Try your request again later." The recorded response is HTTP 400 with __type ResourceInUseException and message "A workflow is currently in progress for the Conformance Pack: <ConformancePackName>. Please try later." — fixed text "A workflow is currently in progress for the Conformance Pack: " and ". Please try later.", with the pack name taken verbatim from the request's ConformancePackName.
Emulator: HTTP 200 with a PutConformancePack success body (ConformancePackArn); no __type, no message. Hypothesis: the pack is settled synchronously, so there is never an in-progress window for the gate to see.
Why: a client that serializes pack updates by catching ResourceInUseException and retrying sees success instead, so a second put silently races the first and the deployed pack contents become whichever write landed last.
Fix: the PutConformancePack handler's pre-write validation plus the conformance-pack state record — the record needs an in-progress workflow state (CREATE_IN_PROGRESS/UPDATE_IN_PROGRESS/DELETE_IN_PROGRESS) and the handler must refuse 400 ResourceInUseException while it holds one.

Cause 2 of 4: DeleteConformancePack on a pack whose workflow is in progress is accepted and actually deletes the pack (step task#3).
AWS: DeleteConformancePack models ResourceInUseException (client error, HTTP 400), documented as "For DeleteConformancePack, a conformance pack creation, update, and deletion is in progress. Try your request again later." The recorded response is HTTP 400 with __type ResourceInUseException and the same message template as cause 1, the pack name coming from the request.
Emulator: HTTP 200 with an empty body ({}), and the pack record is removed.
Why: a delete issued while a pack is still deploying destroys the pack instead of being refused, so a caller following AWS's retry contract loses the pack and its rules with no error.
Fix: the DeleteConformancePack handler's pre-delete validation, against the same in-progress workflow state.

Cause 3 of 4: after that wrongly-accepted delete, DescribeConformancePackStatus never reports the pack again, so a terminal-state wait never completes (step teardown#4).
AWS: DescribeConformancePackStatus returns a ConformancePackStatusDetail per existing pack; the recording shows the pack still present and reaching a terminal ConformancePackState (CREATE_COMPLETE or CREATE_FAILED).
Emulator: every poll returns {"ConformancePackStatusDetails": []}, so the wait for ConformancePackState in [CREATE_COMPLETE, CREATE_FAILED] never resolves and is capped at 180s after 19 attempts.
Why: a client waiting for a pack to settle hangs until its own timeout instead of observing a terminal state, and gets no error telling it the pack is gone.
Fix: downstream of causes 1-2 — once the in-progress delete is refused, the pack record survives and the DescribeConformancePackStatus handler reports it; the state machine must also reach a terminal state observably rather than leaving an empty list.

Cause 4 of 4: the teardown DeleteConformancePack of that pack is refused where AWS deletes it (step teardown#5).
AWS: DeleteConformancePack on an existing pack returns HTTP 200 with an empty body (output Unit); NoSuchConformancePackException is for a pack that does not exist.
Emulator: HTTP 400 (the replay reports the status only), because the pack was already removed by the delete wrongly accepted in cause 2.
Why: teardown of a pack that AWS says still exists fails, so cleanup paths and idempotent delete-at-end scripts error out.
Fix: same component as cause 2 — correcting the in-progress refusal keeps the pack present so its real delete answers 200.

Note: the already-open config issues ("config remediation surface: DescribeRemediationConfigurations mis-mints the configuration ARN..." and "config: 2 net-new causes — PutConfigurationRecorder refuses...") cover unrelated operations and do not carry any of these replay keys.

Traces: config-conformance-pack-put-conflict#task#2 (cause 1), #task#3 (cause 2), #teardown#4 (cause 3), #teardown#5 (cause 4).

## Evidence
Cause 1 — fixture config-conformance-pack-put-conflict step task#2, PutConformancePack: status expected 400, got 200; $.__type: missing (expected 'ResourceInUseException'); $.message: missing (expected 'A workflow is currently in progress for the Conformance Pack: <ConformancePackName>. Please try later.'). Smithy: PutConformancePack errors include ResourceInUseException (httpError 400); its doc lists "For PutConformancePack ... a conformance pack creation, update, and deletion is in progress. Try your request again later."

Cause 2 — step task#3, DeleteConformancePack: status expected 400, got 200; $: empty_body — expected {'__type': 'ResourceInUseException', 'message': 'A workflow is currently in progress for the Conformance Pack: <ConformancePackName>. Please try later.'}, got {}. Smithy: DeleteConformancePack errors = NoSuchConformancePackException, ResourceInUseException (both httpError 400).

Cause 3 — step teardown#4, DescribeConformancePackStatus, 200 vs 200: $: poll capped at 180s (expected the pack's status detail, got {'ConformancePackStatusDetails': []}); $.ConformancePackStatusDetails[0].ConformancePackState: poll: not in ['CREATE_COMPLETE', 'CREATE_FAILED'] after 19 attempts.

Cause 4 — step teardown#5, DeleteConformancePack: status expected 200, got 400 (the divergence reports status only; the pack no longer exists in emulator state because of cause 2). Smithy: DeleteConformancePack output shape Unit, i.e. 200 with an empty body on success.

## Steps to Reproduce
1. Replay fixture config-conformance-pack-put-conflict against the emulator.
2. Step task#1 creates the conformance pack; step task#2 issues a second PutConformancePack for the same ConformancePackName while its workflow should still be in progress — the emulator answers 200 with a ConformancePackArn instead of 400 ResourceInUseException 'A workflow is currently in progress for the Conformance Pack: <name>. Please try later.' (cause 1).
3. Step task#3 issues DeleteConformancePack for the same pack — the emulator answers 200 with an empty body and removes the pack, instead of the same 400 ResourceInUseException (cause 2).
4. Step teardown#4 polls DescribeConformancePackStatus for a terminal ConformancePackState — the emulator returns ConformancePackStatusDetails: [] on every attempt until the 180s cap (cause 3).
5. Step teardown#5 deletes the pack — the emulator answers 400 instead of 200 (cause 4).
