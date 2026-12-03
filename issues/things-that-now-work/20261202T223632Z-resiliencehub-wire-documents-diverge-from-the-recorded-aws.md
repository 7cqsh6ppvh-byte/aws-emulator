Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehub-app-version-draft-composition
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehub-app-version-draft-composition resiliencehub-app-version-publish resiliencehub-grouping-recommendation-task-refusals
Issue-Shape-Id: com.amazonaws.resiliencehub#AwsResilienceHub
Issue-Key: resiliencehub|ResolveAppVersionResources|2xx->2xx|$.resolutionId
Issue-Key: resiliencehub|StartResourceGroupingRecommendationTask|4xx->4xx|$.__type
Issue-Commit: 41e279bd5fc7b87a43388dd42944f7d48343376a

# resiliencehub wire documents diverge from the recorded AWS form: minted resolutionId shape and 404 __type discriminator

> _Note: this issue was identified against the code base at commit `41e279bd5fc7b87a43388dd42944f7d48343376a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ResolveAppVersionResources

## Description
Two net-new causes replayed from the wire corpus against the emulator built from this checkout. Both are resiliencehub restJson1 response-document defects: the emulator reaches the right handler and answers the right HTTP status in both, and the single diverging member in each is a token the service serializes into the body — a server-minted identifier in one, the error-type discriminator in the other. A fixer must close BOTH causes before submitting.

=== Cause 1 of 2: ResolveAppVersionResources mints a resolutionId whose shape is not AWS's (fixture resiliencehub-app-version-draft-composition, step task#12) ===
AWS: Smithy com.amazonaws.resiliencehub#ResolveAppVersionResources, protocol restJson1, POST /resolve-app-version-resources, success 200; output members appArn (Arn, @required, ARN pattern), appVersion (EntityVersion, @required, pattern ^\S{1,50}$), resolutionId (String255, @required, @length 1..255, doc 'The identifier for a specific resolution.') and status (ResourceResolutionStatusType: Failed|InProgress|Pending|Success, @required). The model constrains resolutionId's length only and says nothing about its FORMAT, so the requirement here is recorded behavior only: the recording carries a resolutionId of a particular shape and the corpus asserts that member structurally (the replay prints the expectation as '<shaped-not-asserted>', i.e. the recorded token's shape is the requirement and its per-run text is not). The identifier must additionally stay opaque, unique, and accepted back by DescribeAppVersionResourcesResolutionStatus(resolutionId=...), whose input takes the same String255.
Emulator: answers 200 with appArn, appVersion and status all matching, and a resolutionId that is a bare canonical 36-character hyphenated version-4 UUID — the same generic resource-id minter used for application and resiliency-policy ids. The replay reports `$.resolutionId: value_mismatch (expected '<shaped-not-asserted>', got <a 36-char hyphenated UUID>)`. The particular UUID in any one replay is a per-run value and is not the requirement; the shape class is. Hypothesis: AWS's resolutionId is a differently structured opaque token than the 8-4-4-4-12 UUID form this service uses for app and policy ids — the authoritative shape is the recorded resolutionId in the fixture steps under Traces, which a fixer should read off the recording rather than guess.
Why: resolutionId is the handle a client carries from ResolveAppVersionResources to DescribeAppVersionResourcesResolutionStatus and to resolution-scoped reads. Clients, IaC providers and test fixtures routinely regex-guard or sniff identifier shape, and id-type sniffing that distinguishes an application/policy UUID from a resolution handle mis-classifies the emulator's token; anything asserting the AWS shape fails only against the emulator.
Fix: the id-minting seam this operation's handler reaches — the resolution record's constructor in this service's state, not the handler body (the handler only returns `resolution.resolution_id`). Give a resource resolution its own minter that produces AWS's resolutionId shape, keeping it opaque, unique within a run and across restarts, carrying no ordering or minting instant, and still resolvable by the state's resolution lookup so DescribeAppVersionResourcesResolutionStatus keeps round-tripping it.
Traces: resiliencehub-app-version-draft-composition#task#12 and resiliencehub-app-version-publish#task#6 (one cluster, affected_count 2). Code sites: services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/ops/resolve_app_version_resources.rs lines 193-201 (handler, `store.start_resolution(...)` then `resolution_id: resolution.resolution_id.clone()`) and services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/state.rs (the resolution constructor and the shared `mint_resource_id` helper it calls).
NOTE: a RESOLVED issue, 20261103T031543Z-resiliencehub-resolveappversionresources-returns-a-resolutionid-whose-shape-diverges.md, described this same cluster and is closed, as is 20261122T154253Z-resiliencehub-app-plane-responses-diverge-updateapp-omits-the.md, which owned it earlier; the cluster is reported with owned_by [] in this replay and still diverges, so the earlier fix did not change the minted shape. This issue carries the replay key now.

=== Cause 2 of 2: StartResourceGroupingRecommendationTask's 404 error document carries the bare shape name as __type (fixture resiliencehub-grouping-recommendation-task-refusals, step task#2) ===
AWS: Smithy com.amazonaws.resiliencehub#StartResourceGroupingRecommendationTask, protocol restJson1, POST /start-resource-grouping-recommendation-task, success 200; input appArn (Arn, @required), output appArn/groupingId (String255, @required)/status/errorMessage; declared errors AccessDeniedException (403), ConflictException (409), InternalServerException (500), ResourceNotFoundException (404), ThrottlingException (429), ValidationException (400). Starting a grouping-recommendation task against an appArn that names no existing application is the ResourceNotFoundException case — Smithy com.amazonaws.resiliencehub#ResourceNotFoundException, errorKind client, httpError 404, members message (String500, @length 1..500), resourceId, resourceType, doc 'This exception occurs when the specified resource could not be found.' The 404 status and the error identity ResourceNotFoundException are requirements, and so is the FORM of the token the restJson1 error document uses to carry that identity: the recording asserts `$.__type` structurally ('<shaped-not-asserted>'), i.e. the recorded discriminator's form is the requirement and its literal text is not. The accompanying message is not what diverges here: for this error class the fixed text is AWS's not-found wording and its variable part is the appArn taken from the request, and that member passed. Hypothesis: AWS carries the discriminator as the error's fully-qualified Smithy shape id, `com.amazonaws.resiliencehub#ResourceNotFoundException`, rather than the bare shape name (the usual AWS JSON-family form, and the only form that differs structurally from what the emulator emits); the alternative is that the document omits `__type` entirely and conveys the identity in the `x-amzn-errortype` header. The fixture's own recorded 404 body for task#2 states which — read it before changing the serializer.
Emulator: answers the right status (404) and the right error class, but the body's discriminator is the bare name: `"__type": "ResourceNotFoundException"`, reported as `$.__type: value_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')`. Nothing else in the response diverges — status, message, resourceId and resourceType all match.
Why: `__type` is how a restJson1 client decides WHICH modeled error it was handed. A client that reads the discriminator out of the body and matches it against the error shape ids it knows — a raw/strict HTTP client, a cross-language or hand-rolled client, a proxy or recorder keyed on the qualified shape id — cannot resolve the bare token to com.amazonaws.resiliencehub#ResourceNotFoundException and surfaces the 404 as an unknown or unmodeled error. A caller that distinguishes 'this application does not exist' (benign, create it first) from any other 4xx on a grouping-recommendation start then cannot make that distinction and aborts the flow.
Fix: the service's shared restJson1 error serialization — the member that writes `__type` (and the `x-amzn-errortype` header, which must agree with it), not the operation handler. The handler's refusal construction is already correct: services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/ops/start_resource_grouping_recommendation_task.rs lines 187-189 build `StartResourceGroupingRecommendationTaskErrorModeled::ResourceNotFoundException` via `app_not_found`. The defect applies to every modeled error of every operation in this service, so it belongs in the serializer.
Traces: resiliencehub-grouping-recommendation-task-refusals#task#2 (affected_count 1).
Related but NOT covering it: open issue 20261128T132435Z-resiliencehub-describeapp-404-error-document-carries-the-wrong.md owns the same defect for DescribeApp's teardown#10 cluster (reported owned_by that file in this replay and therefore skipped here); it does not carry this operation's replay key, so this StartResourceGroupingRecommendationTask step is net-new and must be re-replayed separately. Fixing the shared serializer should close both.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ('/__admin/health answered 200 and the :34429 data listener accepts'), bootstrap_signal false, 9 fixtures replayed, 99 steps total, 86 passed, 13 mismatched, 0 errored, 0 blocked, score 86.9%, divergence_count 3.

Cause 1 — service=resiliencehub, operation ResolveAppVersionResources, verdict mismatch, expected status 200, actual status 200:
  divergence_key: service=resiliencehub|ResolveAppVersionResources|status=200->200|keys=$.resolutionId
  detail: "$.resolutionId: value_mismatch (expected '<shaped-not-asserted>', got 'b953bf5b-3655-470d-acac-c2beeb437d2c')" — the UUID shown is one run's value; the requirement is the shape class the recorded identifier has.
  fixture_id: resiliencehub-app-version-draft-composition, step_key: task#12; affected: resiliencehub-app-version-draft-composition#task#12, resiliencehub-app-version-publish#task#6 (affected_count 2)
  stub_path: "" (no unimplemented operation blocks it), owned_by: [] (no OPEN issue carries its replay key)
  Every other asserted member of the 200 body matched: $.appArn, $.appVersion, $.status.

Cause 2 — service=resiliencehub, operation StartResourceGroupingRecommendationTask, verdict mismatch, expected status 404, actual status 404:
  divergence_key: service=resiliencehub|StartResourceGroupingRecommendationTask|status=404->404|keys=$.__type
  detail: "$.__type: value_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')"
  fixture_id: resiliencehub-grouping-recommendation-task-refusals, step_key: task#2; affected: resiliencehub-grouping-recommendation-task-refusals#task#2 (affected_count 1)
  stub_path: "" , owned_by: []
  Reading: status and error class are right; the single diverging member is the error document's `__type` discriminator, asserted by shape rather than literally. The fixed part of the requirement is the 404 status and the error identity ResourceNotFoundException; the variable parts of the accompanying message are the appArn from the request and the resource type from state, and those did not diverge.

Model references used: smithy_query(query="operation", operation="ResolveAppVersionResources,StartResourceGroupingRecommendationTask") on services/service-com-amazonaws-resiliencehub-awsresiliencehub/smithy-model/com-amazonaws-resiliencehub-awsresiliencehub.json (sdkId resiliencehub, protocol restJson1).

Bootstrap gate: resiliencehub is bootstrapped (service-com-amazonaws-resiliencehub-awsresiliencehub is in the resolved set), so both causes are filed rather than deferred.

## Steps to Reproduce
1. git clone the project and boot the emulator built from that checkout.
2. Replay the wire corpus of trace set simparity-wire-aws-v1.

Cause 1 (ResolveAppVersionResources resolutionId shape):
3. Replay fixture resiliencehub-app-version-draft-composition and stop at step task#12. By hand: CreateApp(name=<name>) -> 200, note appArn; add an app component and a physical resource to the draft; then POST /resolve-app-version-resources with {appArn: <arn>, appVersion: "draft"}.
4. Inspect the 200 body: $.resolutionId is a bare 36-character hyphenated version-4 UUID instead of a token of the shape the recording's resolutionId has; $.appArn, $.appVersion and $.status match. The same divergence appears on the published path (resiliencehub-app-version-publish#task#6, appVersion="release").
5. Read the recorded resolutionId in those steps to recover the required shape, then confirm DescribeAppVersionResourcesResolutionStatus still resolves a newly shaped id.

Cause 2 (StartResourceGroupingRecommendationTask 404 __type):
6. Replay fixture resiliencehub-grouping-recommendation-task-refusals and stop at step task#2. By hand: POST /start-resource-grouping-recommendation-task with an appArn that is well-formed for this service but names no existing application.
7. Inspect the raw 404 body: it is {"__type": "ResourceNotFoundException", "message": <AWS not-found wording naming the appArn from the request>, "resourceId": <the appArn>, "resourceType": "App"}. The `__type` token is the bare shape name and does not have the form the recorded 404 asserts. Compare it with the recorded body for task#2 and with the `x-amzn-errortype` header the same response sets.

8. Re-run replay_wire_corpus() and confirm BOTH clusters are gone: service=resiliencehub|ResolveAppVersionResources|status=200->200|keys=$.resolutionId and service=resiliencehub|StartResourceGroupingRecommendationTask|status=404->404|keys=$.__type.
