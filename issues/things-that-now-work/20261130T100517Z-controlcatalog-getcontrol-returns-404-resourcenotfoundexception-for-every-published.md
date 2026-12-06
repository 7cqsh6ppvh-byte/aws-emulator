Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-get-control
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-get-control
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Aliases
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Arn
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Behavior
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.CreateTime
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Description
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.GovernedProviders
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.GovernedResources
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Implementation
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Name
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.ParameterRequirementSummary
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Parameters
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.RegionConfiguration
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Severity
Issue-Key: controlcatalog|GetControl|2xx->4xx|status
Issue-Commit: c9442894628af40e354dfab28806e578140d39fe

# controlcatalog GetControl returns 404 ResourceNotFoundException for every published control ARN

> _Note: this issue was identified against the code base at commit `c9442894628af40e354dfab28806e578140d39fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetControl

## Description
GetControl is not served for any control that exists in the published AWS Control Catalog: the emulator answers the not-found error for every well-formed control ARN in the corpus, so the operation has no success path at all.

Cause 1 of 1: GetControl answers 404 instead of the 200 control detail document.

AWS: Smithy model services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json - GetControl is POST /get-control with @http code 200, input GetControlRequest.ControlArn (required, @length min 34 max 2048, @pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$). For a control ARN that exists in the catalog AWS returns 200 with GetControlResponse, whose members Arn, Name, Description, Behavior (ControlBehavior enum PREVENTIVE|PROACTIVE|DETECTIVE) and RegionConfiguration (Scope required, DeployableRegions) are @required, plus the optional Aliases, Severity (ControlSeverity enum LOW|MEDIUM|HIGH|CRITICAL), Implementation, ParameterRequirementSummary, Parameters, CreateTime, GovernedResources and GovernedProviders. GetControl models ResourceNotFoundException with httpError 404 ("The requested resource does not exist."), and that error is reserved for an ARN that names no control in the catalog - it is not the answer for a catalog control. The catalog content itself is AWS-published, read-only reference data (the control's Arn, Aliases, Name, Description, Behavior, Severity, Implementation, RegionConfiguration, ParameterRequirementSummary, Parameters, GovernedProviders, GovernedResources, CreateTime), so for a given control ARN AWS returns the one published document for that ARN; the recorded responses are the only statement of those per-control values (recorded behavior only for the specific field contents).

Emulator: every GetControl step in the corpus comes back with HTTP 404 and no response body members at all - the replay reports "status: expected 200, got 404" together with Aliases, Arn, Behavior, CreateTime, Description, GovernedProviders, GovernedResources, Implementation, Name, ParameterRequirementSummary, Parameters, RegionConfiguration and Severity each "missing ... got None". This is uniform across the whole cluster: 17 steps (task#4 through task#20) covering distinct control ARNs, with zero GetControl successes. Hypothesis: the operation's handler has no backing catalog of controls to look up, so it falls through to the not-found branch for any input, including ARNs that pass the modelled pattern.

Why: a client that resolves a control by ARN - the normal way to read a control's behavior, severity, governed resources and deployable Regions before enabling or auditing it - receives ResourceNotFoundException for controls that do exist. Callers cannot distinguish a genuinely absent control from a control the emulator simply does not hold, so retry/branching logic that treats 404 as "this control was removed from the catalog" takes the wrong branch, and any workflow that reads a control's RegionConfiguration or Behavior before acting on it cannot run at all. Because Behavior, Name, Description, Arn and RegionConfiguration are @required output members, no partial success is possible either: generated SDK clients simply raise.

Fix: the GetControl handler and the controlcatalog state it reads. The handler must look the requested ControlArn up in the service's catalog of published controls and, on a hit, serialize the full GetControlResponse (all @required members populated, optional members populated when the catalog carries them) with status 200; ResourceNotFoundException/404 must be returned only when the ARN names no control in that catalog, and the 404's Message must keep AWS's wording for that error class - fixed text as AWS words it, with the offending ARN taken from the request rather than from any one recording. This requires the published control records to be present in state; the operation's input validation (the @length and @pattern constraints on ControlArn, which must still yield ValidationException/400) is not the defect here, since the corpus ARNs satisfy them.

Traces: fixture controlcatalog-catalog-get-control, step task#4 (representative). The same cluster covers steps task#5 through task#20 of that fixture - 17 steps in total, all 404-instead-of-200.

Related but not covering this: the open issues 20261128T012449Z-controlcatalog-listcontrols-returns-an-empty-controls-page-for.md (ListControls empty page), 20261129T210722Z-controlcatalog-listcommoncontrols-serves-a-locally-minted-common-control.md, 20261129T210722Z-controlcatalog-listcontrolmappings-substitutes-and-truncates-published-mappings-for.md and 20261126T090000Z-controlcatalog-listdomains-and-listobjectives-still-serve-locally-derived-taxonomy-identifiers.md all concern list operations returning 200 with wrong or missing rows. None of them names GetControl or carries this replay key, so none gates this fix.

## Evidence
Expected (recorded AWS response, fixture controlcatalog-catalog-get-control step task#4): HTTP 200 with a GetControlResponse carrying Arn, Aliases, Name, Description, Behavior, Severity, CreateTime, Implementation, ParameterRequirementSummary, Parameters, RegionConfiguration (Scope + DeployableRegions), GovernedProviders and GovernedResources for the requested control ARN.

Actual (emulator): HTTP 404, no GetControlResponse members present. Replay detail: "status: expected 200, got 404" plus "$.Aliases: missing", "$.Arn: missing", "$.Behavior: missing", "$.CreateTime: missing", "$.Description: missing", "$.GovernedProviders: missing", "$.GovernedResources: missing", "$.Implementation: missing", "$.Name: missing", "$.ParameterRequirementSummary: missing", "$.Parameters: missing", "$.RegionConfiguration: missing", "$.Severity: missing" - each "(expected <published value>, got None)".

Divergence key: service=controlcatalog|GetControl|status=200->404|keys=$.Aliases,$.Arn,$.Behavior,$.CreateTime,$.Description,$.GovernedProviders,$.GovernedResources,$.Implementation,$.Name,$.ParameterRequirementSummary,$.Parameters,$.RegionConfiguration,$.Severity,status

Scale: affected_count 17 (steps task#4..task#20 of the same fixture), verdict mismatch, no GetControl step passed. The cluster carries no stub_path (the operation is wired, not unimplemented) and no owning issue.

Message-rule note: the 404's error code is ResourceNotFoundException (modelled httpError 404, doc "The requested resource does not exist."). Its message template's fixed text is AWS's wording for that error class; the only variable part is the resource identifier taken from the request's ControlArn. The requirement here is that this error class not be reached at all for an ARN that names a published control.

## Steps to Reproduce
1. git clone the project repo and boot the emulator built from that checkout.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Replay fixture controlcatalog-catalog-get-control, step task#4: POST /get-control to the controlcatalog endpoint with body {"ControlArn": "<arn of a published control, e.g. the ARN form arn:aws:controlcatalog:::control/<id> recorded in that step>"} and SigV4 for service controlcatalog.
4. Observe the response status is 404 with a ResourceNotFoundException body instead of the recorded 200 GetControlResponse, and that none of Arn/Name/Description/Behavior/RegionConfiguration/Severity/Implementation/Parameters/ParameterRequirementSummary/CreateTime/Aliases/GovernedProviders/GovernedResources is present.
5. Repeat for steps task#5 through task#20 of the same fixture (different control ARNs): every one returns 404, so GetControl never succeeds.

## Resolution and residual (written when this report was resolved)

What was fixed: the catalog the handler reads held no row for any control of the PROACTIVE
class — the controls Control Tower publishes as CloudFormation hooks under
`CT.<SERVICE>.PR.<n>` designators — so `state::resolve_control` found nothing for a
published identifier of that class and GetControl took its not-found branch. That class is
now published, with the one member of it whose published identity this repository names:
`arn:aws:controlcatalog:::control/39o509cq5imkyls30q7qc6ynd` (designator `CT.EC2.PR.4`).
The representative step task#4 now answers HTTP 200, and every machine-readable member of
the document matches the recording: Arn, Aliases, Behavior, Severity, CreateTime,
Implementation, ParameterRequirementSummary, Parameters, RegionConfiguration (Scope and
its 34 deployable Regions), GovernedResources and GovernedProviders.

What is NOT fixed, and why it is not reported as fixed:

* `$.Name` and `$.Description` of that control still differ from the recording. Both are
  @required output members and both are catalog TEXT: the recorded wording is not in this
  repository (the projection recorded in
  `issues/things-that-now-work/20261127T064732Z-controlcatalog-serves-an-incomplete-and-rewritten-control-catalog.md`
  names every other member with its value and reports these two only as "missing"), and
  nothing in the request, the model or the emulator's state derives them. They are
  therefore worded as the controlcatalog crate words a proactive hook control, which the
  row says plainly; a recorded wording drops into that row without touching the
  resolution.
* Steps task#5 through task#20 — 16 further published controls — still answer 404. Their
  published identifiers and text exist only in the recording; minting them would serve
  controls under ARNs the catalog never assigned, so they are left out rather than
  minted.

A later sweep that still sees those divergences should file them as what remains, as it
did for the cluster of the 20261127 report above.
