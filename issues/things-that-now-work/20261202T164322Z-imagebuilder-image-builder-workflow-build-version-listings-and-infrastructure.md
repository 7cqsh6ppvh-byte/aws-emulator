Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-workflow-build-versions-accumulate-per-semantic-version
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-workflow-build-versions-accumulate-per-semantic-version imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete imagebuilder-workflow-execution-lookups-refuse-unknown-ids imagebuilder-ibp-traj-infra-config-before-instance-profile
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.requestId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-3ddb83f8/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/sim2real-probe-ib-wf-3ddb83f8/1.0.0/2"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[*]
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[*].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-7c80e5d7/1.0.0/1"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-7c80e5d7/1.0.0/1"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-7c80e5d7/1.0.0/2"].tags.internalId
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[arn="arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/sim2real-probe-ib-wf-7c80e5d7/1.0.0/2"].tags.resourceArn
Issue-Key: imagebuilder|ListWorkflowBuildVersions|2xx->2xx|$.workflowSummaryList[*].tags.internalId
Issue-Key: imagebuilder|CreateInfrastructureConfiguration|4xx->4xx|$.message
Issue-Commit: 796dadce57132ccde825a794008b97c58e987829

# Image Builder workflow-build-version listings and infrastructure-configuration refusals diverge from AWS response and message shape

> _Note: this issue was identified against the code base at commit `796dadce57132ccde825a794008b97c58e987829`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkflowBuildVersions

## Description
Three net-new causes on the imagebuilder emulator, all response-fidelity faults on the workflow build-version read path and on the infrastructure-configuration create path. Each must be closed before this issue is resolved.

Cause 1 of 3: ListWorkflowBuildVersions (POST /ListWorkflowBuildVersions) 200 body omits the top-level `requestId`.
  AWS: recorded behavior only — the on-disk Smithy model's ListWorkflowBuildVersionsResponse models only `workflowSummaryList` and `nextToken` (smithy_query shape=ListWorkflowBuildVersionsResponse), yet the recordings show the real service returning a top-level `requestId` string on every successful ListWorkflowBuildVersions body. The recorded value is not asserted (`<shaped-not-asserted>`), so the requirement is that the member is PRESENT and is a non-empty per-call request-id string — never any particular literal, since the recorded id is a per-run value. The same member IS modelled on sibling list outputs (ListComponentsResponse, ListWorkflowStepExecutionsResponse: requestId, NonEmptyString length 1..1024), i.e. it is this service's standard response member.
  Emulator: 200 with the summary list but no `requestId` key at all ($.requestId: missing, expected '<shaped-not-asserted>', got None) on every replayed ListWorkflowBuildVersions call.
  Why: a client that correlates or logs Image Builder calls from the response body's requestId, or that asserts response-shape parity with AWS, sees an absent field on every list call and loses the correlation handle AWS always supplies.
  Fix: the ListWorkflowBuildVersions output serializer — populate `requestId` from the per-request id the handler already holds. Note the open issue 20261128T000127Z-imagebuilder-image-builder-workflow-mutations-omit-requestid-from-the covers only CreateWorkflow and DeleteWorkflow; it does not cover this read operation, so that issue does not close this cause (the two probably share one response-builder).
  Traces: imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4, #task#6, #task#9; imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3, #task#4 (cluster also covers #task#9, imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete#task#2 and imagebuilder-workflow-execution-lookups-refuse-unknown-ids#task#2); imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete#task#5.

Cause 2 of 3: each entry of `workflowSummaryList` omits the service-injected tag entries, so WorkflowSummary.tags carries only the caller's tags.
  AWS: recorded behavior only — WorkflowSummary.tags is a TagMap (keys 1..128 matching ^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$, up to 50 entries) documented as "a list of tags that are defined for the workflow". The recordings show that, besides the tags supplied on CreateWorkflow, every returned summary's `tags` map also contains a `resourceArn` entry whose value is THAT summary's own `arn` (the workflow build-version ARN of the same list element) and an `internalId` entry whose value is shape-asserted only (`<shaped-not-asserted>`, a per-run identifier). The requirement is therefore structural: for each summary, tags = the caller's tags plus resourceArn (equal to that element's arn) plus a non-empty internalId; no recorded literal for internalId is part of it.
  Emulator: returns each summary with only the user tag from the request (e.g. the fixture's single sim2real tag) — both injected keys are absent ($.workflowSummaryList[...].tags.resourceArn: missing; $.workflowSummaryList[...].tags.internalId: missing).
  Why: a client that locates a workflow build version by its resourceArn tag, or that round-trips/compares the tag map it got from a listing against AWS, sees a map that is missing the self-referential ARN tag the service always adds, and any tag-driven lookup finds nothing.
  Fix: the ListWorkflowBuildVersions handler's summary projection (and the workflow state record it reads) — add the service-injected tag entries when building each WorkflowSummary.
  Traces: imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4 (resourceArn on both listed build versions), #task#6; imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 (resourceArn + internalId on both build versions), #task#4.

Cause 3 of 3: CreateInfrastructureConfiguration refuses a nonexistent instance profile with a message that is not AWS's wording.
  AWS: Smithy: CreateInfrastructureConfiguration.instanceProfileName @required, InstanceProfileNameType length 1..256 pattern ^[\w+=,.@-]+$; modelled error InvalidParameterValueException (client, httpError 400, "The value that you provided for the specified parameter is invalid"). The recorded 400 message is "The value supplied for parameter 'instanceProfileName' is not valid. The provided instance profile does not exist. Please specify a different instance profile and try again." Its FIXED text is the template "The value supplied for parameter '<member>' is not valid. " followed by the reason sentence "The provided instance profile does not exist. Please specify a different instance profile and try again."; its only VARIABLE part is the offending member name taken from the request (here instanceProfileName).
  Emulator: same status 400, but message "Invalid parameter value for instanceProfileName: The provided instance profile does not exist. Please specify a different instance profile and try again." — it replaces AWS's "The value supplied for parameter '<member>' is not valid." prefix with its own "Invalid parameter value for <member>:" prefix.
  Why: a client or test that matches the documented AWS message prefix (or presents it to a user) does not recognise the emulator's refusal, even though the status and error class are right; message text is a requirement, not cosmetic.
  Fix: the CreateInfrastructureConfiguration validation path / the shared InvalidParameterValue message formatter for imagebuilder — emit AWS's prefix template with the member name interpolated.
  Traces: imagebuilder-ibp-traj-infra-config-before-instance-profile#task#1.

Context, not a filed cause: at imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#6 and #task#9 the listing ALSO contains an extra build version (…/1.0.0/3) that the recording does not have. That extra resource exists only because the emulator accepted a duplicate CreateWorkflow at #task#3 instead of refusing it, which is already owned by the open issue 20261128T000127Z-imagebuilder-image-builder-skips-its-own-request-validation-and; it should disappear once that refusal is implemented, so it is reported here only so a fixer re-replaying those steps is not surprised by it.

## Evidence
Replayed simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 479 steps, 401 passed, score 83.7%). Net-new imagebuilder divergence clusters:

Cause 1 — requestId absent on ListWorkflowBuildVersions 200 bodies:
  imagebuilder-workflow-build-versions-accumulate-per-semantic-version#task#4: expected 200 / actual 200; $.requestId: missing (expected '<shaped-not-asserted>', got None)
  same fixture #task#6 and #task#9: expected 200 / actual 200; $.requestId: missing
  imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3 and #task#4 (cluster also: same fixture #task#9, imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete#task#2, imagebuilder-workflow-execution-lookups-refuse-unknown-ids#task#2): $.requestId: missing
  imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete#task#5: $.requestId: missing

Cause 2 — service-injected summary tags absent:
  #task#4 of imagebuilder-workflow-build-versions-accumulate-per-semantic-version: $.workflowSummaryList[arn="…workflow/test/<name>/1.0.0/2"].tags.resourceArn: missing (expected that element's own arn, got None); same for the …/1.0.0/1 element.
  #task#6 of the same fixture: $.workflowSummaryList[0].tags.resourceArn: missing (expected the element's own arn, got None); the returned element carries only {'sim2real': '…'} as tags.
  imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one#task#3: for both listed build versions, tags.internalId: missing (expected '<shaped-not-asserted>', got None) AND tags.resourceArn: missing (expected that element's own arn, got None); #task#4 the same for workflowSummaryList[0].

Cause 3 — CreateInfrastructureConfiguration message wording:
  imagebuilder-ibp-traj-infra-config-before-instance-profile#task#1: expected 400 / actual 400
  $.message: value_mismatch — expected "The value supplied for parameter 'instanceProfileName' is not valid. The provided instance profile does not exist. Please specify a different instance profile and try again.", got "Invalid parameter value for instanceProfileName: The provided instance profile does not exist. Please specify a different instance profile and try again."

Model evidence (smithy_query on services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): ListWorkflowBuildVersionsResponse = {workflowSummaryList, nextToken} (no requestId; sibling list outputs DO model it); WorkflowSummary.tags -> TagMap; CreateInfrastructureConfiguration errors include InvalidParameterValueException (400).

No per-run values are asserted here: the requestId and internalId requirements are presence/shape only, and the ARN/name values quoted are templates filled from the request and the emulator's own state.

## Steps to Reproduce
1. Replay fixture imagebuilder-workflow-build-versions-accumulate-per-semantic-version against the emulator and inspect step task#4: PUT /CreateWorkflow twice for one name+semanticVersion (build versions /1 and /2), then POST /ListWorkflowBuildVersions with that workflowVersionArn. The 200 body has no top-level requestId (Cause 1) and each workflowSummaryList element's tags map lacks a resourceArn entry equal to that element's arn (Cause 2).
2. Replay imagebuilder-workflow-build-versions-list-each-build-and-drop-a-deleted-one steps task#3/task#4 for the same two faults plus the missing tags.internalId entry.
3. Replay imagebuilder-workflow-build-versions-list-the-created-build-and-drop-it-on-delete step task#5 for the requestId gap on a list that returns no summaries.
4. Replay imagebuilder-ibp-traj-infra-config-before-instance-profile step task#1: PUT /CreateInfrastructureConfiguration with a valid name/clientToken and an instanceProfileName that does not exist in IAM. The emulator answers 400 with the "Invalid parameter value for instanceProfileName: …" message instead of AWS's "The value supplied for parameter 'instanceProfileName' is not valid. …" wording (Cause 3).
