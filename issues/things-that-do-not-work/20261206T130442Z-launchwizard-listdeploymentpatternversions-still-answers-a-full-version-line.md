Issue-Source: trace-sweep-divergence
Issue-Trace: launch-wizard-workload-catalog-discovery
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: launch-wizard-workload-catalog-discovery
Issue-Shape-Id: com.amazonaws.launchwizard#LaunchWizard
Issue-Key: launchwizard|ListDeploymentPatternVersions|2xx->2xx|$.deploymentPatternVersions[*]
Issue-Key: launchwizard|ListDeploymentPatternVersions|2xx->2xx|$.nextToken
Issue-Commit: 5fa7f818df4c0d6afc8a416fdc3304e10db0393a

# launchwizard ListDeploymentPatternVersions still answers a full version line and omits nextToken

> _Note: this issue was identified against the code base at commit `5fa7f818df4c0d6afc8a416fdc3304e10db0393a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDeploymentPatternVersions

## Description
ONE cause. The page the emulator answers for a scoped ListDeploymentPatternVersions request reports items the recorded page reports none of, and terminates pagination where the recorded page continues it.

Cause 1 of 1: ListDeploymentPatternVersions answers deploymentPatternVersions entries and no nextToken where the recording answers no entry and a continuation token.

AWS: Smithy (services/service-com-amazonaws-launchwizard-launchwizard/smithy-model/com-amazonaws-launchwizard-launchwizard.json), smithy_query(query="operation", operation="ListDeploymentPatternVersions"): @readonly, POST /listDeploymentPatternVersions, success code 200; input workloadName (required, @length 1..100, @pattern ^[A-Za-z][a-zA-Z0-9-_]*$), deploymentPatternName (required, @length 1..256, @pattern ^[A-Za-z0-9][a-zA-Z0-9-]*$), maxResults (@range 1..100), nextToken (@length 1..2048), filters; errors ResourceNotFoundException (404) / ValidationException (400) / InternalServerException (500); @paginated {inputToken nextToken, outputToken nextToken, pageSize maxResults, items deploymentPatternVersions}. smithy_query(query="shape", shape="ListDeploymentPatternVersionsOutput,DeploymentPatternVersionDataSummary,NextToken"): output is deploymentPatternVersions + nextToken (@length 1..2048). Under @paginated, nextToken is the continuation signal: its PRESENCE means further pages remain and its ABSENCE means the listing is exhausted. The model says nothing about which items a given page selects, so the page CONTENT here is recorded behavior only: for the recorded scoped request the recording's 200 body carries NO deploymentPatternVersions entry at indices 0..2 and DOES carry a nextToken (the recorded literal 'opaque-pagination-token' is a per-run placeholder value and is NOT the requirement - only the member's presence, and its conformance to NextToken @length 1..2048, are). Hypothesis: the collection AWS cuts this page out of is wider than the one named pattern's version line, so a scoped request can land on a page that selects none of that pattern's versions while the listing is still unexhausted; the model does not state this and the corpus only shows the resulting page, so the mechanism is a hypothesis and the page shape above is the requirement.

Emulator: HTTP 200 (status matches) with THREE deploymentPatternVersions entries for the requested workload/pattern (deploymentPatternVersionName '1.0.27', '1.0.1', '1.0.0' for SAP / SapHanaHA, each carrying workloadName, deploymentPatternName, a derived description and a featureFlags object) and NO nextToken member at all. Replay reports $.deploymentPatternVersions[0], [1] and [2] as "extra (expected None, got ...)" and $.nextToken as "missing (expected 'opaque-pagination-token', got None)". The handler materialises the resolved pattern's ENTIRE version line and only then pages it, and because the whole line fits inside the requested maxResults it emits no continuation.

Why: a client paging this operation is misled in both directions. Because nextToken is absent, every @paginated consumer - including the AWS SDK paginators, which loop while nextToken is present - treats the listing as COMPLETE and never requests the pages AWS says still remain, silently truncating the version enumeration. And because the page carries version entries the service does not report on that page, a client that takes a version off it and passes it to the downstream deployment calls names a version it was never offered at that point in the enumeration. Neither the 200 status nor the member types are at fault; the page's item selection and its continuation signalling are.

Fix: the ListDeploymentPatternVersions handler's page composition and the continuation it reports - services/service-com-amazonaws-launchwizard-launchwizard/src/ops/list_deployment_pattern_versions.rs, where the resolved pattern's whole version_summaries() set is collected and handed to crate::state::paginate, so the request's page scope never narrows the item set and the helper reports no next_token once the set is exhausted in one page. The continuation must be emitted whenever the enumeration the service exposes is not finished, independently of whether the locally materialised set fit in the page.

Note on already-filed issues: 20261205T033052Z-launchwizard-listdeploymentpatternversions-page-ignores-the-request-s-scope.md is RESOLVED (it sits in issues/things-that-now-work/) with its single cause DECLINED and no behaviour changed, and 20261125T031912Z-launchwizard-listdeploymentpatternversions-ignores-the-request-s-page-scope.md is likewise resolved - so neither covers this step, which is why the replay reports this cluster with no owner. The open issue 20261205T155615Z-launch-wizard-catalog-list-reads-diverge-pattern-display.md covers ListWorkloads / ListWorkloadDeploymentPatterns catalogue text and the absent SO0310 workload only, and does NOT cover ListDeploymentPatternVersions.

Traces: launch-wizard-workload-catalog-discovery#task#5.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, /__admin/health answered 200, steps_total 33, steps_passed 25, steps_mismatched 8, steps_errored 0, steps_blocked 0, score_pct 75.8, bootstrap_signal false, divergence_count 8. Seven of the eight clusters carry owned_by (the open launch-wizard catalogue issue) and are skipped; this is the one cluster with owned_by [] and stub_path "".

Divergence cluster divergence_key=service=launchwizard|ListDeploymentPatternVersions|status=200->200|keys=$.deploymentPatternVersions[0],$.deploymentPatternVersions[1],$.deploymentPatternVersions[2],$.nextToken
fixture_id launch-wizard-workload-catalog-discovery, step_key task#5 (affected: launch-wizard-workload-catalog-discovery#task#5, affected_count 1), verdict mismatch, expected_status 200, actual_status 200.

Detail as reported:
  "$.deploymentPatternVersions[0]: extra (expected None, got {'deploymentPatternVersionName': '1.0.27', 'description': 'Version 1.0.27 of this deployment pattern. Deploy SAP HANA with high availability configured across two Availability Zones.', 'workloadName': 'SAP', 'deploymentPatternName': 'SapHanaHA', 'featureFlags': {'cloudFormationOutput': {'configuration': {'fields': []}, 'status': 'DISABLED'}, 'modifyDeployments': {'status': 'DISABLED'}, 'postDeploymentSteps': {'status': 'DISABLED'}, 'updateFromVersion': []}})"
  "$.deploymentPatternVersions[1]: extra (expected None, got {'deploymentPatternVersionName': '1.0.1', ... same members ...})"
  "$.deploymentPatternVersions[2]: extra (expected None, got {'deploymentPatternVersionName': '1.0.0', ... same members ...})"
  "$.nextToken: missing (expected 'opaque-pagination-token', got None)"

Expected (recording): 200 with no deploymentPatternVersions entry at indices 0..2 and nextToken PRESENT. The recorded token literal is a per-run placeholder and is not part of the requirement; the requirement is that the member is present and satisfies NextToken @length 1..2048.
Actual (emulator): 200 with three entries as above and nextToken absent.

No status code, error code or error message diverges in this cluster: both sides answer 200 and no error is involved.

Model references: smithy_query(query="operation", operation="ListDeploymentPatternVersions", model_path="services/service-com-amazonaws-launchwizard-launchwizard/smithy-model/com-amazonaws-launchwizard-launchwizard.json") - POST /listDeploymentPatternVersions, code 200, readonly, paginated {inputToken nextToken, outputToken nextToken, pageSize maxResults, items deploymentPatternVersions}, maxResults @range 1..100, nextToken @length 1..2048, errors 404/400/500. smithy_query(query="shape", shape="DeploymentPatternVersionDataSummary,ListDeploymentPatternVersionsOutput,NextToken") - output members deploymentPatternVersions + nextToken.

Code: services/service-com-amazonaws-launchwizard-launchwizard/src/ops/list_deployment_pattern_versions.rs lines 224-252 collect pattern.version_summaries() in full (filtered only by the request's filters), and lines 262-287 hand that whole set to crate::state::paginate(summaries, input.max_results, input.next_token, scoped_cursor) and return the helper's next_token - so the page is cut from the locally materialised line and the continuation is omitted as soon as that line fits one page.

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from that checkout (the data listener answers and /__admin/health returns 200).
2. Replay trace set simparity-wire-aws-v1.
3. Replay fixture launch-wizard-workload-catalog-discovery and stop at step task#5 - POST /listDeploymentPatternVersions with the scoped request the fixture records (workloadName SAP, deploymentPatternName SapHanaHA, with the step's maxResults page scope).
4. Compare the 200 body with the recorded response: the emulator returns three deploymentPatternVersions entries (1.0.27, 1.0.1, 1.0.0) where the recording carries no entry at indices 0..2.
5. Check the nextToken member: the emulator omits it entirely where the recording carries one, so the page reports the enumeration as exhausted.
6. Drive the operation with an SDK paginator: because nextToken is absent the paginator stops after the first page, while the recorded page says further pages remain.
