Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-workflow-build-versions-accumulate-per-semantic-version
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-workflow-build-versions-accumulate-per-semantic-version imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-acaef96b/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-acaef96b/1.0.0/2"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/1"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/2"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/2"].tags.resourceArn
Issue-Related: 20261202T164322Z-imagebuilder-image-builder-workflow-build-version-listings-and-infrastructure.md
Issue-Commit: 09badd98601998079619fe12c3f3de49f931c9f7

# ListWorkflowBuildVersions omits requestId and the service-injected resourceArn/internalId summary tags

> _Note: this issue was identified against the code base at commit `09badd98601998079619fe12c3f3de49f931c9f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkflowBuildVersions

## Description
Two net-new divergence clusters on the imagebuilder emulator, both response-fidelity faults on the ListWorkflowBuildVersions read path. Each must be closed before this issue is resolved.

Related open issue, which does NOT cover these clusters: 20261202T164322Z-imagebuilder-image-builder-workflow-build-version-listings-and-infrastructure describes the same two faults, but its recorded replay key binds to workflow ARNs from an earlier run (workflow/test/...-3ddb83f8, workflow/build/...-7c80e5d7), so the clusters below are reported as unowned by the replay and are filed here with their current replay bindings. A fixer closing one should expect to close both; the shared component is the ListWorkflowBuildVersions output serializer and summary projection.

Cause 1 of 2: the ListWorkflowBuildVersions 200 body omits the top-level requestId AND each workflowSummaryList element's tags map omits the service-injected resourceArn entry.
  AWS: recorded behavior only for requestId — the on-disk Smithy model's ListWorkflowBuildVersionsResponse models only {workflowSummaryList, nextToken} (smithy_query shape=ListWorkflowBuildVersionsResponse), yet the recording shows the real service returning a top-level requestId string on every successful ListWorkflowBuildVersions body. The recorded value is asserted by shape only ('<shaped-not-asserted>'), so the requirement is that the member is PRESENT and is a non-empty per-call request id; no literal id is part of the requirement, since it is a per-run value. The same member IS modelled on sibling list outputs (Smithy: ListComponentsResponse.requestId -> NonEmptyString @length 1..1024, "The request ID that uniquely identifies this request"), i.e. it is this service's standard response member. For the tags: Smithy WorkflowSummary.tags -> TagMap (@length 1..50, keys 1..128 matching ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$), documented as "Contains a list of tags that are defined for the workflow"; the recording shows that besides the tags supplied on CreateWorkflow, each returned summary's tags map also contains a resourceArn entry whose value equals THAT summary's own arn (the workflow build-version ARN of the same list element). The requirement is structural: tags = the caller's tags plus a resourceArn entry equal to that element's arn.
  Emulator: status 200 matches, but the body has no requestId key at all ($.requestId: missing, expected '<shaped-not-asserted>', got None) and each summary carries only the caller's tag, with no resourceArn key ($.workflowSummaryList[arn="...workflow/test/<name>/1.0.0/2"].tags.resourceArn: missing, expected that element's own arn, got None; same for the .../1.0.0/1 element).
  Why: a client that correlates or logs Image Builder calls from the response body's requestId loses the correlation handle AWS always supplies, and a client that locates a workflow build version by its resourceArn tag, or that compares/round-trips a tag map obtained from a listing against AWS, finds the self-referential ARN tag the service always adds to be absent, so any tag-driven lookup returns nothing.
  Fix: the ListWorkflowBuildVersions output serializer (populate requestId from the per-request id the handler already holds) and the handler's WorkflowSummary projection / the workflow state record it reads (add the service-injected tag entries when building each summary). Note the open issue 20261128T000127Z-imagebuilder-image-builder-workflow-mutations-omit-requestid-from-the covers only CreateWorkflow and DeleteWorkflow, not this read operation, so it does not close this cause.
  Traces: imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4.

Cause 2 of 2: the same listing also omits the service-injected internalId tag entry, alongside the missing resourceArn entry and the missing top-level requestId, on a build-only workflow listing.
  AWS: recorded behavior only — besides resourceArn, the recording shows each returned WorkflowSummary.tags map containing an internalId entry whose value is asserted by shape only ('<shaped-not-asserted>', a per-run identifier). The requirement is therefore structural: for each summary, tags = the caller's tags plus resourceArn (equal to that element's arn) plus a non-empty internalId; no recorded literal for internalId is part of it. requestId as in Cause 1 (presence of a non-empty per-call id).
  Emulator: status 200 matches, but for both listed build versions tags.internalId: missing (expected '<shaped-not-asserted>', got None) and tags.resourceArn: missing (expected that element's own arn, got None), and $.requestId: missing.
  Why: a client reading the service-assigned internal identifier or the ARN tag off a listing sees neither, so tag-keyed bookkeeping that works against AWS silently produces empty values against the emulator.
  Fix: the ListWorkflowBuildVersions summary projection and the workflow state record it reads — persist and emit both injected tag entries for every workflow type (build as well as test), not only the caller's tags.
  Traces: imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 (cluster also covers #task#5 of the same fixture).

## Evidence
Replayed simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 479 steps, 406 passed, score 84.8%, 15 divergence clusters). The two clusters below are the only ones carrying neither a stub_path nor an owned_by.

Cause 1 — imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4, ListWorkflowBuildVersions, expected 200 / actual 200:
  $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-acaef96b/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)
  $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-acaef96b/1.0.0/1"].tags.resourceArn: missing (expected that element's own arn, got None)
  $.requestId: missing (expected '<shaped-not-asserted>', got None)
  divergence_key: service=imagebuilder|ListWorkflowBuildVersions|status=200->200|keys=$.requestId,$.workflowSummaryList[...].tags.resourceArn

Cause 2 — imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 (cluster also: #task#5), ListWorkflowBuildVersions, expected 200 / actual 200:
  $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/2"].tags.internalId: missing (expected '<shaped-not-asserted>', got None)
  $.workflowSummaryList[arn="...workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)
  $.workflowSummaryList[arn="...workflow/build/sim2real-probe-ib-wf-5a15e191/1.0.0/1"].tags.internalId: missing; .tags.resourceArn: missing
  $.requestId: missing (expected '<shaped-not-asserted>', got None)

Model evidence (smithy_query on services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): ListWorkflowBuildVersionsResponse = {workflowSummaryList, nextToken} — no requestId modelled, while the sibling ListComponentsResponse DOES model requestId (NonEmptyString, length 1..1024); WorkflowSummary.tags -> TagMap (length 1..50, TagKey 1..128 pattern ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, TagValue 0..256).

No per-run value is asserted as a requirement here: requestId and internalId are presence/non-empty-shape requirements, and the ARNs quoted are the element's own arn — a template filled from the emulator's own state, not a literal from one recording. The generated workflow names (sim2real-probe-ib-wf-acaef96b, -5a15e191) are per-run and are quoted only to identify the steps.

## Steps to Reproduce
1. Replay fixture imagebuilder-workflow-build-versions-accumulate-per-semantic-version and inspect step task#4: PUT /CreateWorkflow twice for one name + semanticVersion with type TEST (producing build versions .../1.0.0/1 and /2), then POST /ListWorkflowBuildVersions with that workflowVersionArn. Observe the 200 body has no top-level requestId and neither workflowSummaryList element's tags map contains a resourceArn entry equal to that element's arn (Cause 1).
2. Replay fixture imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one and inspect step task#3 (and #task#5): create two BUILD-type workflow build versions, then POST /ListWorkflowBuildVersions. Observe that, for both listed build versions, tags lacks both internalId and resourceArn, and the body again lacks requestId (Cause 2).
3. Compare against the recording: every successful ListWorkflowBuildVersions body carries a non-empty requestId, and every WorkflowSummary.tags carries the caller's tags plus resourceArn (= that element's arn) plus a non-empty internalId.
