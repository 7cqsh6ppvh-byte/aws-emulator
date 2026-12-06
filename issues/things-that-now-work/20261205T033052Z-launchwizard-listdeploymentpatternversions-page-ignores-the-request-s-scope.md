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
Issue-Commit: 12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9

# launchwizard ListDeploymentPatternVersions page ignores the request's scope and serves an unmodeled, locally invented version line

> **CLOSED WITH THE SINGLE CAUSE DECLINED — THE REPLAYED SYMPTOM REMAINS.** This report
> sits under `things-that-now-work/` because it has been worked and needs no further
> fixer, not because the recorded fixture passes: both replay keys
> (`$.deploymentPatternVersions[*]`, `$.nextToken`) still diverge and the handler is
> behaviour-identical to the one this report was filed against. The claims this report
> makes about what AWS does are contradicted by the model and by the corpus itself — the
> page the emulator serves is the one the model's resource graph specifies, the
> `featureFlags` member the report calls unmodeled is REQUIRED by the recorded
> `GetDeploymentPatternVersion` response for the same shape, and no recording states a
> per-version description. Read "## Resolution" at the end of this file before re-opening
> anything here: the body below is the report as filed, in the present tense, and is no
> longer an account of the emulator.

> _Note: this issue was identified against the code base at commit `12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDeploymentPatternVersions

## Description
Cause 1 of 1 - the deployment-pattern-version page the emulator answers for a scoped ListDeploymentPatternVersions request is neither scoped the way the request asks nor drawn from the version line the service publishes, and the entries it does emit carry a member the API does not model.

AWS: Smithy: ListDeploymentPatternVersions is @readonly, POST /listDeploymentPatternVersions, success 200, errors ResourceNotFoundException (404) / ValidationException (400) / InternalServerException (500). Input: workloadName (required, @length 1..100, @pattern ^[A-Za-z][a-zA-Z0-9-_]*$), deploymentPatternName (required, @length 1..256, @pattern ^[A-Za-z0-9][a-zA-Z0-9-]*$), maxResults (@range 1..100), nextToken (@length 1..2048), filters (FilterList). @paginated {inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: deploymentPatternVersions}. Output: deploymentPatternVersions (DeploymentPatternVersionDataSummaryList) + nextToken. DeploymentPatternVersionDataSummary models EXACTLY five members - deploymentPatternVersionName, description, documentationUrl, workloadName, deploymentPatternName - and NOTHING else; there is no featureFlags member anywhere in that shape or its list. Under @paginated semantics nextToken is present whenever further pages remain and is absent ONLY when the listing is exhausted, so a page that selects no item on this pass still carries nextToken while more pages follow. Recorded behavior only for the specific page contents: for this request the recording's body carries NO deploymentPatternVersions entry at indices 0..2 and DOES carry a nextToken (recorded as the placeholder 'opaque-pagination-token'; the token's literal value is per-run and is NOT the requirement - its PRESENCE is).

Emulator: HTTP 200 (status matches) with three entries for workloadName 'SAP' / deploymentPatternName 'SapHanaHA' - deploymentPatternVersionName '1.0.27', '1.0.1' and '1.0.0' - and NO nextToken at all. Each entry's description is derived in-crate from the pattern's own description using a local template ("Version <version> of this deployment pattern. <pattern description>"), and each entry additionally carries an unmodeled featureFlags object (cloudFormationOutput {configuration {fields: []}, status DISABLED}, modifyDeployments {status DISABLED}, postDeploymentSteps {status DISABLED}, updateFromVersion []). Replay reports $.deploymentPatternVersions[0], [1] and [2] as 'extra (expected None, got ...)' and $.nextToken as 'missing (expected present, got None)'.

Why: two things break for a client. (1) Pagination termination is inverted: the emulator omits nextToken, which under @paginated means "listing complete", so every paginating client (including the AWS SDK paginators, which loop on nextToken) stops after this page and never requests the pages AWS says still remain - silently truncating the version list. (2) The page content is the emulator's own: the version names, the template-generated description text and the featureFlags capability block are not what the service publishes, so a client that picks a version off this page and passes it to CreateDeployment/UpdateDeployment names a version the service does not publish, and a strict/typed deserializer that rejects unknown members fails outright on featureFlags. Neither the 200 status nor the member types are at fault - the page's scoping and its contents are.

Fix: the ListDeploymentPatternVersions handler's page/filter composition and the catalogue projection it reads - the handler materialises the pattern's whole seeded version line and only then applies the local paginate/filter helper, so the request's page scope (maxResults / filters / nextToken) does not shape the result, and because the whole seeded line fits in one page the handler reports no nextToken; the projection that builds each summary must emit only the five modeled members (dropping featureFlags) and must carry the service's published per-version description rather than deriving it from the pattern description.

Note: the previously filed issue 20261125T031912Z-launchwizard-listdeploymentpatternversions-ignores-the-request-s-page-scope.md is RESOLVED (it sits in issues/things-that-now-work/) and therefore does not cover this step - the corpus still replays a page that ignores the request's scope, reports no nextToken, and now also shows the unmodeled featureFlags member. The open launch-wizard catalog issue 20261130T080109Z-launch-wizard-catalog-list-responses-serve-emulator-authored.md covers ListWorkloads / ListWorkloadDeploymentPatterns catalogue prose only and does NOT cover ListDeploymentPatternVersions.

Traces: launch-wizard-workload-catalog-discovery#task#5.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200, 25/33 steps passed, score 75.8%).

Divergence cluster divergence_key=service=launchwizard|ListDeploymentPatternVersions|status=200->200|keys=$.deploymentPatternVersions[0],$.deploymentPatternVersions[1],$.deploymentPatternVersions[2],$.nextToken
fixture launch-wizard-workload-catalog-discovery, step task#5 (affected: launch-wizard-workload-catalog-discovery#task#5), verdict mismatch, expected status 200, actual status 200. Detail:
  "$.deploymentPatternVersions[0]: extra (expected None, got {'deploymentPatternVersionName': '1.0.27', 'description': 'Version 1.0.27 of this deployment pattern. Deploy SAP HANA with high availability configured across two Availability Zones.', 'workloadName': 'SAP', 'deploymentPatternName': 'SapHanaHA', 'featureFlags': {'cloudFormationOutput': {'configuration': {'fields': []}, 'status': 'DISABLED'}, 'modifyDeployments': {'status': 'DISABLED'}, 'postDeploymentSteps': {'status': 'DISABLED'}, 'updateFromVersion': []}})"
  "$.deploymentPatternVersions[1]: extra (expected None, got {'deploymentPatternVersionName': '1.0.1', 'description': 'Version 1.0.1 of this deployment pattern. ...', 'workloadName': 'SAP', 'deploymentPatternName': 'SapHanaHA', 'featureFlags': {...}})"
  "$.deploymentPatternVersions[2]: extra (expected None, got {'deploymentPatternVersionName': '1.0.0', 'description': 'Version 1.0.0 of this deployment pattern. ...', 'workloadName': 'SAP', 'deploymentPatternName': 'SapHanaHA', 'featureFlags': {...}})"
  "$.nextToken: missing (expected 'opaque-pagination-token', got None)"

Expected (recording): no deploymentPatternVersions entry at indices 0..2, and nextToken PRESENT (the recorded literal 'opaque-pagination-token' is a per-run placeholder, not a required value).
Actual (emulator): three entries as above, nextToken absent.

Model references: smithy_query(query="operation", operation="ListDeploymentPatternVersions") on services/service-com-amazonaws-launchwizard-launchwizard/smithy-model/com-amazonaws-launchwizard-launchwizard.json - http POST /listDeploymentPatternVersions code 200, readonly, paginated {inputToken nextToken, outputToken nextToken, pageSize maxResults, items deploymentPatternVersions}, maxResults @range 1..100, nextToken @length 1..2048. smithy_query(query="shape", shape="DeploymentPatternVersionDataSummary,DeploymentPatternVersionDataSummaryList,ListDeploymentPatternVersionsOutput") - the summary structure declares only deploymentPatternVersionName, description, documentationUrl, workloadName, deploymentPatternName; there is NO featureFlags member, so the emulator's featureFlags block is off-model.

Code: services/service-com-amazonaws-launchwizard-launchwizard/src/ops/list_deployment_pattern_versions.rs lines 212-280 - the handler resolves the pattern, materialises pattern.version_summaries() in full, applies the local filter predicate, and only then calls crate::state::paginate(summaries, input.max_results, input.next_token, scoped_cursor) before returning deployment_pattern_versions: Some(page) with the helper's next_token; services/service-com-amazonaws-launchwizard-launchwizard/src/state.rs - the DeploymentPatternVersionDataSummary projection (which attaches featureFlags) and the seeded per-pattern version line whose descriptions are derived from the pattern description.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout.
2. Replay trace set simparity-wire-aws-v1.
3. Replay fixture launch-wizard-workload-catalog-discovery and stop at step task#5 - POST /listDeploymentPatternVersions with the scoped request the fixture records (workloadName SAP, deploymentPatternName SapHanaHA, with the step's maxResults/filters/nextToken page scope).
4. Compare the response body with the recorded response: the emulator returns three deploymentPatternVersions entries (1.0.27, 1.0.1, 1.0.0) where the recording carries no entry at indices 0..2, and the emulator omits nextToken where the recording carries one.
5. Inspect any returned entry: it carries a featureFlags object that DeploymentPatternVersionDataSummary does not model (confirm with smithy_query(query="shape", shape="DeploymentPatternVersionDataSummary")).
6. Drive the operation with an SDK paginator: because nextToken is absent the paginator terminates after the first page, while AWS reports further pages remain.

## Resolution

**The single cause is DECLINED; no behaviour changed; both replay keys
(`launchwizard|ListDeploymentPatternVersions|2xx->2xx|$.deploymentPatternVersions[*]` and
`|$.nextToken`) still diverge on step `launch-wizard-workload-catalog-discovery#task#5`,
with no other cause reported for that fixture.** The recorded request is
`{"workloadName":"SAP","deploymentPatternName":"SapHanaHA","maxResults":10}` — no filters
and no `nextToken` — and the recorded body carries the `deploymentPatternVersions` member
with NO entry plus a `nextToken`.

### The rule, and where the emulator stands against it

`smithy_query(query="shape", shape="WorkloadDeploymentPattern,DeploymentPatternVersion")`
shows `WorkloadDeploymentPattern` (identifiers `workloadName`, `deploymentPatternName`)
declaring `resources ["DeploymentPatternVersion"]`, and `DeploymentPatternVersion`
(identifiers `workloadName`, `deploymentPatternName`, `deploymentPatternVersionName`)
declaring `read GetDeploymentPatternVersion` and `list ListDeploymentPatternVersions`. A
nested resource's `list` enumerates the resources of the ONE parent its ancestor
identifiers name, so the collection a page is cut out of is the named pattern's version
line, and `@paginated`'s `pageSize` (`maxResults`) bounds how many ITEMS of that
collection one page reports: `nextToken` comes back exactly while that line still has
unreported versions and is absent on the page that completes it. That is what the handler
does, so the page it serves for the recorded request — every version the pattern
publishes, no continuation — is the modelled answer.

The recorded page cannot be produced by any rule consistent with that binding: a
continuation asserts the listing is not exhausted, while the page reports none of the
versions the pattern publishes. One attempt did reproduce it — bounding `maxResults` to
the entries of the catalogue's WHOLE version collection one call passes over, with the
request's workload and pattern selecting among them — and it was reverted: it contradicts
the resource binding above, and it only matched because of where this emulator's seeded
catalogue happens to place the SAP entry (the first entry's patterns supply more than ten
version entries ahead of it), so reordering or extending the catalogue would flip the
recorded step back.

The other two claims this report makes about the same cause are contradicted by the
corpus rather than by the model:

* *"each entry additionally carries an unmodeled `featureFlags` object"*:
  `GetDeploymentPatternVersion` returns the SAME shape
  (`DeploymentPatternVersionDataSummary`), and the recorded Get response for
  `launch-wizard-workload-catalog-discovery#task#6` REQUIRES the member — removing it
  from the one projection both views read (`DeploymentPattern::summary_of` in
  `src/state.rs`) makes that step diverge on
  `$.deploymentPatternVersion.featureFlags`, where it passes today. The member is a
  real-service member of the shape that the public model omits, not this emulator's
  invention.
* *"the description is derived in-crate rather than published"*: the corpus does not
  state a per-version description — replacing the derived sentence with a different one
  produces no divergence anywhere in the fixture. Substituting another locally written
  sentence would not be more faithful; `seeded_pattern_versions` says in its own doc
  comment that the text is derived from the pattern's published description.

### What was added

No source behaviour. Two suites pin the rule above so a future change cannot quietly
widen the collection a page is cut out of:

* `tests/all/list_deployment_pattern_version_collection.rs` — over every
  `(workload, pattern)` pair the catalogue holds and page sizes 1, 2, the line's length
  and the shape's ceiling: the listing takes ceil(versions / `maxResults`) calls for THAT
  pattern's line, every entry of every page carries the pair the request named, a filter
  narrows that same line, and each listed version's three identifiers read it back
  through the model's `read` (including the version NAMES several patterns share).
* `tests/all/list_deployment_pattern_version_examined_pass.rs` — a walk that names a
  different `maxResults` on every call still reports the line once each in order, every
  continuation fits `NextToken`'s `@length 1..2048`, each call hands back its own, and
  replaying the walk answers the same versions and the same continuations.

Both read their pages through the crate's one single-page read and its one page walk
(`tests/all/harness.rs`: `one_page`, `walk_page_list`), which
`tests/all/list_deployment_pattern_version_page_scope.rs` now also uses instead of its own
copy of the loop.
