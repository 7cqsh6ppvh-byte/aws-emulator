Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-workflow-build-versions-accumulate-per-semantic-version
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-workflow-build-versions-accumulate-per-semantic-version imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-85b0b190/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-85b0b190/1.0.0/2"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/1"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/2"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/2"].tags.resourceArn
Issue-Commit: 04b309bb17756cbfe408c00f33238f2e47fbe914

# Image Builder ListWorkflowBuildVersions omits the service-injected summary tags

> _Note: this issue was identified against the code base at commit `04b309bb17756cbfe408c00f33238f2e47fbe914`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkflowBuildVersions

## Description
Two net-new divergence clusters on the imagebuilder emulator's ListWorkflowBuildVersions read path. Both are the same class of response-fidelity fault: the WorkflowSummary.tags map the emulator returns carries only the caller's tags and is missing the tag entries the real service injects into every returned summary. They are filed together because they share one root cause in the summary projection, but they are two distinct recorded clusters and BOTH must be re-replayed and closed before this issue is resolved.

Cause 1 of 2: ListWorkflowBuildVersions over the build versions of a `test`-type workflow returns each summary without the `resourceArn` tag entry.
  AWS: recorded behavior only — the on-disk Smithy model defines WorkflowSummary.tags as a TagMap (1..50 entries; keys 1..128 matching ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, values 0..256) documented as "Contains a list of tags that are defined for the workflow", and says nothing about injected entries. The recordings show that, in addition to the tags supplied on CreateWorkflow, EVERY summary the real service returns carries a `resourceArn` tag whose value is that same list element's own `arn` (its workflow build-version ARN). The requirement is structural and self-referential — for each element, tags = caller tags + resourceArn equal to that element's `arn` — never a particular recorded ARN literal, since the workflow name and build-version number come from the request and the emulator's own state.
  Emulator: HTTP 200 with the correct set of build versions, but neither returned summary has a `resourceArn` key in its tags map: `$.workflowSummaryList[arn="...workflow/test/<name>/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)` and the same for the `.../1.0.0/1` element. Only the caller's own tag is present.
  Why: a client that resolves a listed workflow build version back to its ARN through the tag map AWS always populates, or that compares/round-trips the tag map it received from a listing, finds the self-referential ARN tag absent on every element, so tag-driven lookups return nothing and parity assertions fail even though the status and the element set are right.
  Fix: the ListWorkflowBuildVersions handler's WorkflowSummary projection (and the workflow state record it reads from) — inject the service tag entries when building each summary, deriving resourceArn from the element's own ARN rather than from the request.
  Traces: imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4 (both listed build versions of the test workflow).

Cause 2 of 2: ListWorkflowBuildVersions over the build versions of a `build`-type workflow returns each summary without BOTH injected tag entries — `resourceArn` and `internalId`.
  AWS: recorded behavior only — same TagMap shape as above. The recordings show each returned summary's tags map containing a `resourceArn` entry equal to that element's own `arn` AND an `internalId` entry whose recorded value is shape-asserted only (`<shaped-not-asserted>`), i.e. a per-run service-generated identifier. The requirement is therefore presence and shape: a non-empty internalId string per summary, plus the self-referential resourceArn; no recorded internalId literal is part of the requirement.
  Emulator: HTTP 200 with the correct build versions, but for both listed elements `tags.internalId: missing (expected '<shaped-not-asserted>', got None)` and `tags.resourceArn: missing (expected that element's own arn, got None)`.
  Why: as above, plus a client that keys off the service's internalId tag (for example to correlate a listed build version with other Image Builder responses) sees no such entry at all.
  Fix: same component as Cause 1 — the summary projection must add both injected tag entries, with internalId sourced from the per-resource identifier the state layer already assigns.
  Traces: imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 (cluster also covers #task#5 of the same fixture).

Relation to already-open issues: the open issue 20261202T164322Z-imagebuilder-image-builder-workflow-build-version-listings-and-infrastructure describes this same class of fault under its Cause 2, but its recorded replay keys bind to different workflow resources (workflow/test/sim2real-probe-ib-wf-3ddb83f8 and workflow/build/sim2real-probe-ib-wf-7c80e5d7) and the replay reports the two clusters above as owned by no open issue. They are therefore filed here so the fixer actually re-replays them; a fix to that issue's Cause 2 may well close these at the same time, in which case re-replaying the two fixture steps named above is all that is needed to confirm it.

## Evidence
Replayed trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 479 steps, 418 passed, score 87.3%). The two net-new (owned_by empty, stub_path empty) imagebuilder clusters:

Cause 1 — imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4, operation ListWorkflowBuildVersions, expected status 200 / actual status 200:
  $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-85b0b190/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)
  $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-85b0b190/1.0.0/1"].tags.resourceArn: missing (expected that element's own arn, got None)

Cause 2 — imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 (cluster also: #task#5 of the same fixture), operation ListWorkflowBuildVersions, expected status 200 / actual status 200:
  $.workflowSummaryList[arn="...workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/2"].tags.internalId: missing (expected '<shaped-not-asserted>', got None)
  $.workflowSummaryList[arn="...workflow/build/sim2real-probe-ib-wf-0de2dbfb/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)
  $.workflowSummaryList[...1.0.0/1"].tags.internalId: missing (expected '<shaped-not-asserted>', got None)
  $.workflowSummaryList[...1.0.0/1"].tags.resourceArn: missing (expected that element's own arn, got None)

Model evidence (smithy_query on services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): WorkflowSummary = {arn (WorkflowBuildVersionArn), name, version, description, changeDescription, type, owner, state, dateCreated, tags -> TagMap}; TagMap length 1..50, TagKey length 1..128 pattern ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, TagValue length 0..256; ListWorkflowBuildVersionsResponse = {workflowSummaryList, nextToken}. The model does not state the injected entries, hence "recorded behavior only" for them.

No per-run value is asserted as a requirement: the resourceArn expectation is each element's own ARN (built from the request's workflow name/type and the emulator's own build-version counter), and internalId is a presence/non-empty-string requirement only. The ARNs, workflow names and account id quoted above are the recording's fill-ins for those templates.

## Steps to Reproduce
1. Replay fixture imagebuilder-workflow-build-versions-accumulate-per-semantic-version and inspect step task#4: PUT /CreateWorkflow twice for one name + semanticVersion of type `test` (producing build versions .../1.0.0/1 and .../1.0.0/2), then POST /ListWorkflowBuildVersions with that workflowVersionArn. Each returned workflowSummaryList element's `tags` map carries only the caller's tag and has no `resourceArn` entry equal to that element's `arn` (Cause 1).
2. Replay fixture imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one and inspect step task#3 (and #task#5 in the same cluster): create two build versions of a `build`-type workflow, then POST /ListWorkflowBuildVersions. Each returned summary's tags map is missing BOTH the `resourceArn` entry (equal to that element's arn) and a non-empty `internalId` entry (Cause 2).
3. Both steps answer 200 with the right elements, so diff only the per-element `tags` map against the recorded response to see the two injected entries that are absent.
