Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehub-app-version-draft-composition
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehub-app-version-draft-composition resiliencehub-app-version-publish
Issue-Shape-Id: com.amazonaws.resiliencehub#AwsResilienceHub
Issue-Key: resiliencehub|ResolveAppVersionResources|2xx->2xx|$.resolutionId
Issue-Commit: 4267f6598fac7ac1fd3d582cbefbd58fc9998cad

# resiliencehub ResolveAppVersionResources mints a fresh resolutionId instead of the resolution the flow already bound

> _Note: this issue was identified against the code base at commit `4267f6598fac7ac1fd3d582cbefbd58fc9998cad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ResolveAppVersionResources

## Description
1 cause (reached from two fixtures, one cluster).
  AWS: Smithy (AwsResilienceHub, restJson1): ResolveAppVersionResources returns required members appArn, appVersion, resolutionId (String255, @length 1..255) and status (ResourceResolutionStatusType: Failed|InProgress|Pending|Success); HTTP 200. The model puts no format or derivation rule on resolutionId, so for the identifier's VALUE this is recorded behavior only: at this point in the recorded resolve flow the response's resolutionId is the value the flow had already bound for this (appArn, appVersion) resolution — the shape-aware comparator accepts it as a shaped id and still reports value_mismatch, i.e. the emulator's value is not the resolution handle this step is required to report. Status 200 and every other member match.
  Emulator: on every ResolveAppVersionResources call it starts a brand-new resolution and reports its freshly minted handle — a random hyphenated v4 UUID (got '87a3a662-5e0e-4e4d-bc87-9b80a9539a56' at this step), unrelated to anything the flow saw before. See ResourceResolution::started_at / mint_resolution_id, which mint a new uuid per call, and start_resolution, which pushes a new resolution onto the version's history unconditionally.
  Why: a client that resolves an app version and then correlates the resolution it is given — polling DescribeAppVersionResourcesResolutionStatus, or reading resolution-scoped resources after a publish — is handed a different handle than the one the flow (and any id the client cached or derived from an earlier step of the same flow) refers to. Resolve-then-read loops that re-resolve an already-resolving version see the in-progress resolution replaced rather than reported, so the status and the resource mapping a client reads belong to a different resolution than the one it asked about. Hypothesis: AWS reports the version's CURRENT resolution rather than starting an extra one when a resolution for that app version is already in flight.
  Fix: the ResolveAppVersionResources handler and the resolution state it writes (services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/ops/resolve_app_version_resources.rs calling crate::state::start_resolution) — the handler must report the resolution handle this flow has already bound for the addressed (appArn, appVersion) instead of unconditionally minting a new one.
  Traces: resiliencehub-app-version-draft-composition#task#12 (representative), resiliencehub-app-version-publish#task#6.

## Evidence
Replay of trace set simparity-wire-aws-v1, cluster service=resiliencehub|ResolveAppVersionResources|status=200->200|keys=$.resolutionId (verdict mismatch, 2 affected steps):
- fixture resiliencehub-app-version-draft-composition, step task#12 (representative)
- fixture resiliencehub-app-version-publish, step task#6
Detail: "$.resolutionId: value_mismatch (expected '<shaped-not-asserted>', got '87a3a662-5e0e-4e4d-bc87-9b80a9539a56')". Expected status 200, actual status 200 — only $.resolutionId diverges. The quoted UUID is one run's generated value and is not itself a requirement; the requirement is that the member report the resolution handle the step is bound to, not a newly minted one. stub_path and owned_by are both empty, so the step is neither blocked by an unimplemented operation nor covered by an open issue.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the resiliencehub wire fixtures.
2. resiliencehub-app-version-draft-composition, step task#12: run the recorded draft-composition flow up to the resolve step (CreateApp, draft app-version edits, then POST /resolve-app-version-resources with that appArn and appVersion).
3. Observe the 200 response's resolutionId: a fresh random v4 UUID, different from the resolution handle the flow already bound, so the step is reported as a value mismatch on $.resolutionId.
4. resiliencehub-app-version-publish, step task#6 reproduces the same divergence on the publish flow (appVersion addressing the published release).
5. Call POST /resolve-app-version-resources twice for the same appArn/appVersion within RESOLUTION_SPAN: each call answers a different resolutionId and pushes an extra resolution onto the version's history.
