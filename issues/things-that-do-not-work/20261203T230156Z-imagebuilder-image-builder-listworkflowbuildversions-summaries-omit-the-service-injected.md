Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-workflow-build-versions-accumulate-per-semantic-version
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-workflow-build-versions-accumulate-per-semantic-version imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-39400a1f/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-39400a1f/1.0.0/2"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0e02dbf7/1.0.0/1"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0e02dbf7/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0e02dbf7/1.0.0/2"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-0e02dbf7/1.0.0/2"].tags.resourceArn
Issue-Commit: 002ef043d5d13740c981347db8ff9bebd0df2eab

# Image Builder ListWorkflowBuildVersions summaries omit the service-injected tag entries

> _Note: this issue was identified against the code base at commit `002ef043d5d13740c981347db8ff9bebd0df2eab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkflowBuildVersions

## Description
Two net-new divergence clusters on the imagebuilder emulator's ListWorkflowBuildVersions read path. Both are the same class of response-fidelity fault: each returned WorkflowSummary's `tags` map is missing the entries the real service injects alongside the caller's tags. Each cause below must be closed before this issue is resolved, and each names its own fixture and step.

Cause 1 of 2: on a listing that returns MORE THAN ONE build version, every element of `workflowSummaryList` is returned without a `resourceArn` tag entry.
  AWS: Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): ListWorkflowBuildVersions POST /ListWorkflowBuildVersions, output ListWorkflowBuildVersionsResponse = {workflowSummaryList: WorkflowSummaryList, nextToken}; WorkflowSummary.tags -> TagMap (map, 1..50 entries, keys TagKey length 1..128 pattern ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, values TagValue length 0..256), documented only as "Contains a list of tags that are defined for the workflow". The model does not state the injected entries, so for them: recorded behavior only — the recording shows every returned summary's tags map containing, in addition to the tags supplied on CreateWorkflow, a `resourceArn` entry whose value is THAT element's own `arn` (the workflow build-version ARN of the same list element). The requirement is structural and self-referential: for each summary, tags = the caller's tags PLUS resourceArn == that element's arn. No literal ARN from one recording is part of the requirement; the ARN is composed from the partition/region/account and the workflow type/name/semantic version/build number of the element being serialized.
  Emulator: status matches (expected 200, actual 200) and both build versions are listed, but each element's tags map carries only the caller's tag, with no resourceArn key — `$.workflowSummaryList[arn="...workflow/test/<name>/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)` and the same for the `.../1.0.0/1` element.
  Why: a client that locates or filters a workflow build version by its resourceArn tag, or that round-trips the tag map it read back from a listing, gets a map AWS never returns: the self-referential ARN tag is absent, so tag-driven lookups find nothing and tag comparisons against AWS fail even though the summary bodies otherwise agree.
  Fix: the ListWorkflowBuildVersions handler's WorkflowSummary projection (and the stored workflow state record it reads) — inject the resourceArn tag, derived from the element's own ARN, when building each summary.
  Traces: imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4.

Cause 2 of 2: the same listing path also omits the `internalId` tag entry, so BOTH injected entries are absent from every summary.
  AWS: recorded behavior only (same TagMap model as above) — besides `resourceArn`, each returned summary's tags map contains an `internalId` entry. Its recorded value is shape-asserted only (`<shaped-not-asserted>`), i.e. a per-run identifier, so the requirement is presence of a non-empty internalId value, never any particular recorded literal.
  Emulator: expected 200 / actual 200, but for both listed build versions `tags.internalId: missing (expected '<shaped-not-asserted>', got None)` AND `tags.resourceArn: missing (expected that element's own arn, got None)`.
  Why: a client that reads the service-assigned internal identifier off a listed workflow (or asserts tag-map parity with AWS) sees it absent on every element, so any code keyed on it degrades silently rather than erroring.
  Fix: the same ListWorkflowBuildVersions summary projection / workflow state record — assign an internal id at CreateWorkflow time and surface it as the internalId tag on every summary.
  Traces: imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3.

Related already-open issue, which does NOT cover these two clusters: 20261202T164322Z-imagebuilder-image-builder-workflow-build-version-listings-and-infrastructure describes the same class of fault under its Cause 2, but its recorded replay keys are bound to other workflow resources (sim2real-probe-ib-wf-3ddb83f8, sim2real-probe-ib-wf-7c80e5d7), and the replay reports these two clusters as unowned, so a fix validated only against that issue's keys would leave these steps unexercised. They probably share one root cause in the summary projection; close both pointers.

## Evidence
Replay of simparity-wire-aws-v1 against the booted emulator (emulator_up=true, "/__admin/health answered 200 and the :35397 data listener accepts"; 479 steps total, 423 passed, 51 mismatched, 5 blocked, score 88.3%, 8 divergence clusters). The two clusters below are the only ones reported with an empty `stub_path` and an empty `owned_by`.

Cause 1 — divergence_key service=imagebuilder|ListWorkflowBuildVersions|status=200->200|...tags.resourceArn
  fixture_id: imagebuilder-workflow-build-versions-accumulate-per-semantic-version, step_key: task#4, verdict mismatch, expected_status 200, actual_status 200
  detail:
    $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/<workflow-name>/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None)
    $.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/<workflow-name>/1.0.0/1"].tags.resourceArn: missing (expected that element's own arn, got None)
  affected_count 1.

Cause 2 — divergence_key service=imagebuilder|ListWorkflowBuildVersions|status=200->200|...tags.internalId,...tags.resourceArn
  fixture_id: imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one, step_key: task#3, verdict mismatch, expected_status 200, actual_status 200
  detail: for BOTH listed build versions (.../workflow/build/<workflow-name>/1.0.0/1 and /2)
    tags.internalId: missing (expected '<shaped-not-asserted>', got None)
    tags.resourceArn: missing (expected that element's own arn, got None)
  affected: this fixture's task#3 and task#5 (affected_count 2).

Model evidence (smithy_query, model_path services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json):
  ListWorkflowBuildVersions: http POST /ListWorkflowBuildVersions code 200; output ListWorkflowBuildVersionsResponse {workflowSummaryList, nextToken}; paginated items=workflowSummaryList.
  WorkflowSummary members: arn (WorkflowBuildVersionArn), name, version, description, changeDescription, type, owner, state, dateCreated, tags -> TagMap (1..50).
  TagMap: key TagKey length 1..128 pattern ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, value TagValue length 0..256.

No per-run value is asserted as a requirement here: internalId is presence/shape only, and every ARN quoted is a template filled from the request and the emulator's own state (account, region, workflow type, name, semantic version, build number). Generated workflow names, the account id and the region in the recorded strings are environment values, not requirements.

## Steps to Reproduce
1. Replay fixture imagebuilder-workflow-build-versions-accumulate-per-semantic-version against the booted emulator and inspect step task#4: PUT /CreateWorkflow twice for one name + semanticVersion of type `test` (producing build versions .../1.0.0/1 and .../1.0.0/2) with a caller tag, then POST /ListWorkflowBuildVersions with that workflowVersionArn. Both summaries come back 200 but each element's tags map holds only the caller's tag — no resourceArn entry equal to that element's own arn (Cause 1).
2. Replay fixture imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one and inspect step task#3: create two `build`-type build versions of one workflow, then POST /ListWorkflowBuildVersions. Each returned summary is missing BOTH the internalId entry and the resourceArn entry from tags (Cause 2); the cluster's step task#5 shows the same after the delete.
3. In both cases compare the returned `tags` of each workflowSummaryList element against the recorded response: AWS returns the caller's tags plus resourceArn (== that element's arn) plus a non-empty internalId.
