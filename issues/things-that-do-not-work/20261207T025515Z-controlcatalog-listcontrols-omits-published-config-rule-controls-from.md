Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule controlcatalog-catalog-list-controls-aws-securityhub-securitycontrol
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[*]
Issue-Commit: 534997cef0326c5e349135937db36dc96d924382

# controlcatalog ListControls omits published Config-rule controls from the implementation-filtered page

> _Note: this issue was identified against the code base at commit `534997cef0326c5e349135937db36dc96d924382`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
This issue carries 1 cause: the emulator's controlcatalog control table does not hold the full published set of AWS::Config::ConfigRule-backed controls, so a ListControls page filtered on that implementation type comes back HTTP 200 and schema-valid but short — published controls that AWS returns in the page are absent from `$.Controls` altogether. This is a membership defect, not a text or severity defect: the records are missing, not merely reworded.

Cause 1 of 1: ListControls filtered on implementation type AWS::Config::ConfigRule drops published controls. (fixture controlcatalog-catalog-list-controls-aws-config-configrule, step task#9)
  AWS: Smithy ListControls -> POST /list-controls, http code 200, readonly, paginated (inputToken NextToken / outputToken NextToken / pageSize MaxResults, items Controls); output member `Controls` is `required` (list of ControlSummary). ControlSummary.Arn is `required`, length 34..2048, pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$; `Name` and `Description` are `required`; `Aliases`, `Behavior`, `Severity`, `ParameterRequirementSummary`, `Implementation`, `CreateTime`, `GovernedResources`, `GovernedProviders` are optional members that AWS does populate for Config-rule controls. The input filter is ControlFilter.Implementations (ImplementationFilter.Types, length exactly 1), documented as "you can filter for controls implemented as Amazon Web Services Config Rules by specifying AWS::Config::ConfigRule as a type". ListControls enumerates a fixed, AWS-published catalog with no account-specific content, so the full membership of the filtered page is a requirement rather than an environment-dependent value. Recorded behavior: the page filtered on Types=["AWS::Config::ConfigRule"] contains, among others, control `arn:aws:controlcatalog:::control/5b7z25mxeg9slqbc518xu5sv0` — Name 'Checks if an Application Load Balancer scheme is internal', Description 'Checks if an Application Load Balancer scheme is internal. The rule is NON_COMPLIANT if configuration.scheme is not set to internal.', Aliases ['CONFIG.ELASTICLOADBALANCING.DT.6'], Behavior 'DETECTIVE', Severity 'HIGH', ParameterRequirementSummary 'NONE', Implementation {Type 'AWS::Config::ConfigRule', Identifier 'ALB_INTERNAL_SCHEME_CHECK'}, GovernedProviders ['AWS'], GovernedResources ['AWS::ElasticLoadBalancingV2::LoadBalancer'].
  Emulator: answers HTTP 200 (status matches, so no error-code or message divergence is involved) with a well-formed ListControlsResponse whose `Controls` list is missing that published element entirely — the replay reports `$.Controls[0]: missing (expected {...}, got None)`, i.e. the emulator's list is shorter than the recorded one and the published Config-rule control is nowhere in the returned page. The same cluster recurs across every paging step of the fixture (task#9 through task#36), so the shortfall is in the backing catalog, not in one page boundary.
  Why: a client that enumerates Config-rule-implemented controls — to build a compliance matrix, to map an AWS Config rule identifier such as ALB_INTERNAL_SCHEME_CHECK back to a control ARN, or to assert that a required control exists before enabling it — sees a catalog that is missing controls AWS publishes. The lookup silently returns nothing for a control that does exist, an "is this control available?" check reports false, and because the list is short the paging arithmetic a client derives from it (counts, NextToken-driven totals) is wrong too. Nothing in the response signals the omission: the status is 200 and every returned record is schema-valid.
  Fix: the controlcatalog control seed/state table that backs ListControls — its membership for implementation type AWS::Config::ConfigRule. The implementation-type filter predicate and the response serializer behave correctly here (the surviving records are well formed and correctly filtered); what is missing is catalog rows.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#9 (representative; cluster also covers task#10, task#11, task#13 through task#33 and task#36 of the same fixture).

Relation to open issues: several controlcatalog ListControls issues are open — "controlcatalog ListControls reports wrong Severity and synthetic ARNs for published Config controls", "controlcatalog ListControls returns stale control text under generated ARNs for storage and security controls", "controlcatalog ListControls downgrades and inflates published control Severity values", "controlcatalog ListControls fabricates hex control identifiers instead of catalog-assigned ARNs", "ListControls serves wrong CreateTime and reworded Description for published Config controls" and the cross-operation bundle "Catalog listings omit published records and return emulator-authored substitutes" (which covers ListCommonControls, ListDomains and ListObjectives, not ListControls). Each of those describes records that ARE returned but carry wrong field values, or omissions in other operations. The replay reported this cluster as unowned — no open issue carries its replay key — so fixing any of them does not close this one: the requirement here is that the published AWS::Config::ConfigRule control rows exist in the catalog at all.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout.

Cluster (verdict=mismatch, owned_by=[], stub_path=""):
  service: controlcatalog
  operation: ListControls
  fixture_id: controlcatalog-catalog-list-controls-aws-config-configrule
  step_key: task#9
  expected_status: 200, actual_status: 200
  divergence_key: service=controlcatalog|ListControls|status=200->200|keys=$.Controls[0]
  affected_count: 1185; affected steps include controlcatalog-catalog-list-controls-aws-config-configrule#task#9, #task#10, #task#11, #task#13 .. #task#33, #task#36.

Expected vs actual, verbatim from the replay detail:
  $.Controls[0]: missing (expected {'Aliases': ['CONFIG.ELASTICLOADBALANCING.DT.6'], 'Arn': 'arn:aws:controlcatalog:::control/5b7z25mxeg9slqbc518xu5sv0', 'Behavior': 'DETECTIVE', 'CreateTime': 1731283200.0, 'Description': 'Checks if an Application Load Balancer scheme is internal. The rule is NON_COMPLIANT if configuration.scheme is not set to internal.', 'GovernedProviders': ['AWS'], 'GovernedResources': ['AWS::ElasticLoadBalancingV2::LoadBalancer'], 'Implementation': {'Identifier': 'ALB_INTERNAL_SCHEME_CHECK', 'Type': 'AWS::Config::ConfigRule'}, 'Name': 'Checks if an Application Load Balancer scheme is internal', 'ParameterRequirementSummary': 'NONE', 'Severity': 'HIGH'}, got None)

No status, error-code or error-message divergence is involved: expected and actual status are both 200 and the emulator's response is a valid ListControlsResponse. The only divergence is list membership — the published control record is absent from `$.Controls`.

The quoted ARN, alias, identifier and CreateTime are the published catalog's own fixed values for this control (ListControls enumerates a static AWS-published catalog), not per-run values: there is no request- or account-derived content in a ControlSummary. The requirement is that the emulator's AWS::Config::ConfigRule-filtered page contain the published control rows; the specific ARN above is one example drawn from the recording.

Model citations (smithy_query against services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json):
  ListControls: http {method POST, uri /list-controls, code 200}; input {NextToken (httpQuery nextToken, length max 1024), MaxResults (httpQuery maxResults, range 1..100), Filter -> ControlFilter}; output {Controls required (list), NextToken}; errors AccessDeniedException 403, InternalServerException 500 (retryable), ThrottlingException 429 (throttling), ValidationException 400; readonly; paginated {inputToken NextToken, outputToken NextToken, pageSize MaxResults, items Controls}.
  ControlFilter: {Implementations -> ImplementationFilter, GovernedProviders (list, length 1..1)}.
  ImplementationFilter: {Types -> ImplementationTypeFilterList (length 1..1), Identifiers -> ImplementationIdentifierFilterList (length 1..1)}.
  ControlSummary: Arn required (length 34..2048, pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$), Name required, Description required, plus Aliases, Behavior, Severity, ParameterRequirementSummary, Implementation, CreateTime, GovernedResources, GovernedProviders.

## Steps to Reproduce
1. Clone this repository and boot the emulator built from the checkout.
2. Replay the bound wire corpus (trace set simparity-wire-aws-v1) with replay_wire_corpus().
3. Representative step: fixture `controlcatalog-catalog-list-controls-aws-config-configrule`, step `task#9`. It issues POST /list-controls with a ControlFilter whose Implementations.Types is ["AWS::Config::ConfigRule"] (with the fixture's MaxResults/NextToken paging).
4. The emulator answers HTTP 200 — the same status as the recording — so the divergence is invisible from the status line. Diff the returned `$.Controls` list against the recorded one keyed on `Arn`.
5. Observe that the published control `arn:aws:controlcatalog:::control/5b7z25mxeg9slqbc518xu5sv0` ('Checks if an Application Load Balancer scheme is internal', Implementation.Identifier 'ALB_INTERNAL_SCHEME_CHECK') is absent from the emulator's page, and that the emulator's list is shorter than the recorded page.
6. Walk the fixture's remaining paging steps (task#10, task#11, task#13 .. task#33, task#36) — the same cluster recurs, confirming the omission is in the catalog membership rather than at one page boundary.
7. Equivalent manual check: enumerate ListControls with Filter.Implementations.Types=["AWS::Config::ConfigRule"], follow NextToken to exhaustion, collect every returned `Arn`, and compare the resulting set against the recorded set for the same filter.
