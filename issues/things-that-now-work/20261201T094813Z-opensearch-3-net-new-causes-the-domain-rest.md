Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch.deploy-domain-cfn-access-policy-enforced opensearch.upgrade-domain-server-managed-progress-tracking opensearch.index-settings-unicode-analyzer-rejected
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch.deploy-domain-cfn-access-policy-enforced|_wait_data_plane_ready#9|TimeoutError|raise TimeoutError("the domain data plane to admit the allowed principal: the run budget ended first; not graded")
Issue-Key: opensearch.upgrade-domain-server-managed-progress-tracking|run#14|AssertionError|raise AssertionError(f"upgrade never reached a terminal UPGRADE step; last GetUpgradeStatus {observed_status!r}")
Issue-Key: opensearch.index-settings-unicode-analyzer-rejected|_sustained_error_code#19|Timeout|time.sleep(interval_s)
Issue-Commit: 16b67d9164788a4b987f7d6b996f1e8f52a6218c

# opensearch: 3 net-new causes — the domain REST endpoint never admits the principal its AccessPolicies Allows, a service-managed UpgradeDomain is never observed reaching a terminal UPGRADE step, and the CreateIndex/UpdateIndex surface on a fresh domain cannot be driven to a verdict

> _Note: this issue was identified against the code base at commit `16b67d9164788a4b987f7d6b996f1e8f52a6218c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetUpgradeStatus

## Description
Three net-new root causes on the opensearch service, grounded in the three failing opensearch checks the replay report marked neither ALREADY FILED nor OWNED.

Cause 1 of 3 — the domain REST endpoint never admits the principal its AccessPolicies explicitly Allows. Failing check: opensearch.deploy-domain-cfn-access-policy-enforced.
AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService) models DomainStatus.AccessPolicies as the domain's resource policy; it is enforced at the domain's REST endpoint, not on the control-plane index APIs. Wire shapes of data-plane answers are recorded behavior only: a principal an Allow statement names for es:* gets HTTP 200 on GET /_cluster/health and 200/201 on PUT /<index>/_doc/<id>, and a principal an explicit Deny names gets HTTP 403 whose body says the principal is not authorized (fixed text: the 'is not authorized to perform' / explicit-deny wording; variable: the role ARN from the request and the action attempted).
Emulator: after the CFN stack deploys the domain and DescribeDomain reports Processing=false with an Endpoint, the signed GET /_cluster/health as the ALLOWED role never stops being refused — the check's poll (which returns as soon as the status is anything other than 403) is still refusing when the run budget ends, so the allowed principal's write, the denied principal's 403 body and the positive-control read are never evaluated. No AWS-conformant verdict is ever produced for either principal.
Why: a client cannot rely on the domain resource policy for anything — the policy round-trips through the control plane but the endpoint neither honours an Allow nor produces a distinguishable refusal for a Deny, so authorization behaviour for OpenSearch domains is effectively absent.
Fix: the domain REST data plane's authentication and resource-policy evaluation path (admit an allowed SigV4 principal with 200, refuse a denied one with 403 and the not-authorized body).

Cause 2 of 3 — a service-managed engine upgrade is never observable reaching a terminal UPGRADE step. Failing check: opensearch.upgrade-domain-server-managed-progress-tracking.
AWS: GetUpgradeStatus (GET /2021-01-01/opensearch/upgradeDomain/{DomainName}/status) answers UpgradeStep (PRE_UPGRADE_CHECK | SNAPSHOT | UPGRADE), StepStatus (FAILED | IN_PROGRESS | SUCCEEDED | SUCCEEDED_WITH_ISSUES) and UpgradeName; GetUpgradeHistory answers UpgradeHistories with UpgradeStatus and a non-empty StepsList; DescribeDomain then reports EngineVersion equal to the TargetVersion. The model fixes no durations, so the pacing is recorded behavior only: the walk is service-managed — no client-driven step call advances it — and each state is reachable by the NEXT call a client issues rather than only after a fixed wall-clock span. Every call answers HTTP 200; no refusal is involved.
Emulator: the sequence CreateDomain -> poll DescribeDomain to idle -> UpgradeDomain -> poll GetUpgradeStatus never produces a GetUpgradeStatus observation at all: the check reports 'upgrade never reached a terminal UPGRADE step; last GetUpgradeStatus None', i.e. the domain/upgrade waits consumed the client's entire budget before a single status read could be taken, so UpgradeStep=UPGRADE with a terminal StepStatus, the UpgradeName, the history entry's StepsList and the post-upgrade EngineVersion are all unobserved. Hypothesis: the transient domain/upgrade windows are paced on wall clock rather than on observation, so each transition costs a polling client a whole poll interval.
Why: a client orchestrating an engine upgrade (CloudFormation-style, CLI wait loop, test harness) concludes the domain is stuck and the upgrade never happened, on a sequence AWS completes.
Fix: the pacing of transient domain/upgrade state in the opensearch domain state module, so a state a client must observe is readable on the next call it issues. Note: open issue 20261129T215902Z-opensearch-the-wall-clock-domain-work-window-costs-5b8296.md names this same check but carries a different replay key (it was filed against a 'Check timed out after 60.0s' signature in _wait_domain_active); the failure has since moved to the GetUpgradeStatus poll never being entered, and the report marks the check neither ALREADY FILED nor OWNED, so it is re-filed here as a live grounded cause.

Cause 3 of 3 — the index-management surface on a freshly created domain cannot be driven to a verdict. Failing check: opensearch.index-settings-unicode-analyzer-rejected.
AWS: CreateIndex/UpdateIndex/GetIndex/DeleteIndex on an OpenSearch_2.19 domain answer Status CREATED/UPDATED/DELETED and GetIndex echoes the schema nested under the index name; recorded behavior for this scenario is that a custom analyzer with a NON-ASCII name is refused by CreateIndex with code DependencyFailureException and the message 'The domain is not available now, please try again later.' (fixed text, no variable part), sustained, while the byte-identical schema with an ASCII analyzer name is CREATED and round-trips, and a GetIndex for the never-created index is refused ResourceNotFoundException 'Resource index <name> does not exist' (fixed text with the index name from the request).
Emulator: the check never reaches any of those assertions — it is killed at the harness's per-check cap ('Check timed out after 60.0s'). The only sleeps on its path are the 20 s-interval retry it applies to a CreateIndex/UpdateIndex answered DependencyFailureException/ThrottlingException and the 30 s-interval domain-active poll, so the observed cost is the emulator answering the control arm's index calls with a transient refusal (or the domain not being readable as settled) rather than accepting them promptly. Hypothesis: the same wall-clock provisioning window as Cause 2 keeps CreateIndex answering DependencyFailureException on a domain that already reports Processing=false with an Endpoint. No wrong status code or message was observed for an individual call.
Why: a client cannot create, update or read an index on a domain the control plane reports as ready, and cannot distinguish a real refusal (a non-ASCII analyzer name) from the transient one every call gets.
Fix: the CreateIndex/UpdateIndex readiness gate for a domain that reports Processing=false — an index call on a settled domain must be accepted on the next call rather than after a wall-clock window, so that the one genuine refusal (the non-ASCII analyzer name) is attributable.

Traces: see trace_ids.

## Evidence
Suite replay: 310/368 passed (84.2%); service opensearch 245/281 with 36 failures, 33 of them OWNED/ALREADY FILED. The three remaining:

### opensearch
[error] opensearch.deploy-domain-cfn-access-policy-enforced
  File "check_opensearch_deploy_domain_cfn_access_policy_enforced.py", line 88, in run: _wait_data_plane_ready(ctx, base_url, allowed_creds)
  TimeoutError: the domain data plane to admit the allowed principal: the run budget ended first; not graded
  (the waiter returns on ANY status other than 403, so the allowed principal was being refused 403 for the whole wait)
  Expected: allowed role -> 200 on GET /_cluster/health, 200/201 on PUT /<index>/_doc/1; denied role -> 403 whose body says not authorized / access denied / forbidden; the refused read leaves the document intact.

[mismatch] opensearch.upgrade-domain-server-managed-progress-tracking
  File "check_opensearch_upgrade_domain_server_managed_progress_tracking.py", line 67, in run
  AssertionError: upgrade never reached a terminal UPGRADE step; last GetUpgradeStatus None
  Expected: GetUpgradeStatus alone advances to UpgradeStep 'UPGRADE' with StepStatus 'SUCCEEDED' (or 'SUCCEEDED_WITH_ISSUES') and a non-empty UpgradeName; GetUpgradeHistory's newest entry reaches the same terminal UpgradeStatus with a non-empty StepsList; DescribeDomain reports EngineVersion == TargetVersion. Enum values are the fixed text; UpgradeId, TargetVersion and timestamps are the variable parts.
  Actual: not one GetUpgradeStatus response was obtained (None), so no status, code or message diverged — the walk was simply never observable inside a client's budget.

[mismatch] opensearch.index-settings-unicode-analyzer-rejected
  Error: Check timed out after 60.0s
  Expected: control CreateIndex (ASCII analyzer name) -> Status CREATED and GetIndex echoes settings.index.analysis.analyzer.<name> and mappings.properties.title.analyzer; UpdateIndex (mappings only) -> UPDATED; CreateIndex with the analyzer named '自定义分析器_ünïcödé_анализатор' -> sustained DependencyFailureException 'The domain is not available now, please try again later.'; GetIndex on it -> ResourceNotFoundException 'Resource index <index> does not exist'; DeleteIndex -> DELETED and the name is reusable.
  Actual: no assertion reached inside the per-check cap; the only sleeping on that path is the 20 s retry of an index call answered DependencyFailureException/ThrottlingException and the 30 s domain-active poll.

## Steps to Reproduce
Cause 1: deploy a CloudFormation stack with an AWS::OpenSearchService::Domain (t3.small.search x1, gp3 10 GiB) whose AccessPolicies Allows role A and Denies role B on es:*; wait for Processing=false with an Endpoint; AssumeRole A and send a SigV4 ('es') signed GET https://<Endpoint>/_cluster/health. It must answer 200 (the emulator keeps answering 403). Then PUT /<index>/_doc/1 as A (200/201), GET it as B (403 with a not-authorized body) and GET it as A again (200, _source intact).

Cause 2: GetCompatibleVersions, pick an OpenSearch_x.y -> OpenSearch_x.y pair, CreateDomain on the source version, poll DescribeDomain until Processing=false, call UpgradeDomain(DomainName, TargetVersion), then poll ONLY GetUpgradeStatus every 2 s: it must advance to UpgradeStep='UPGRADE' with a terminal StepStatus and a non-empty UpgradeName without any client-driven step call, GetUpgradeHistory's newest entry must reach a terminal UpgradeStatus with a non-empty StepsList, and DescribeDomain must report EngineVersion == TargetVersion. Confirm by observation (tight re-reads), not by sleeping.

Cause 3: CreateDomain with EngineVersion OpenSearch_2.19 (t3.small.search x1, gp3 10 GiB), wait for Processing=false with an Endpoint, then immediately CreateIndex with IndexSchema {settings.index.analysis.analyzer.<ascii-name> = {type: custom, tokenizer: standard}, mappings.properties.title.analyzer = <ascii-name>}: it must answer Status CREATED on the next call rather than DependencyFailureException. Then UpdateIndex (mappings only) -> UPDATED, and CreateIndex with a non-ASCII analyzer name -> sustained DependencyFailureException 'The domain is not available now, please try again later.' with nothing created.

Re-replay exactly the three check ids in trace_ids to confirm the fixes.

## Resolution

**Cause 1 — the domain REST endpoint and the resource policy: FIXED.** The published endpoint
resolves the principal the request's credential speaks for and evaluates the domain's
`AccessPolicies` for every route, so an allowed principal is admitted and a denied one is
refused `403` with IAM's own sentence. `opensearch.deploy-domain-cfn-access-policy-enforced`
replays PASSED against this checkout, and
`tests/all/ready_domain_serves_the_next_call.rs::the_published_endpoint_admits_the_allowed_principal_on_the_first_request`
pins the whole sequence (the allowed session's first health read and its write served, both of
the denied session's reads refused with the explicit-deny clause and no document content, and
the stored document intact afterwards).

**Cause 2 — the upgrade walk: not a defect of this emulator.** A client that starts an upgrade
and polls ONLY `GetUpgradeStatus` observes every step in order, never backwards, reaches
`UPGRADE`/`SUCCEEDED`, and then reads the history's newest entry terminal with its whole
`StepsList` and the domain on the target version — pinned over three source releases spanning
both engines and a line crossing by `tests/all/upgrade_walk_observability.rs`, beside the
sequence `tests/all/upgrade_progress_convergence.rs` already drives. The replayed check never
issues a `GetUpgradeStatus` at all: a 70 s delay inserted in that handler (and in
`GetUpgradeHistory`) left the replay verdict byte-identical, while the same delay in
`UpgradeDomain` timed the check out AT that call — so it reaches the upgrade and then skips its
status-poll phase. Making the domain's provisioning window instant only moved the failure from
the check's own `_wait_domain_active` sleep to its `run#14` assertion with the status still
unread.

**Cause 3 — the index-management surface: not a defect of this emulator.** Every index call on
a domain the control plane reports ready is served on the FIRST call, and the one refusal left
is attributable to the request — pinned over three engine releases by
`tests/all/ready_domain_serves_the_next_call.rs::an_index_call_on_a_ready_domain_is_served_on_the_first_call`,
beside the name rule `tests/all/index_management_rules.rs` already pins over five scripts and
every kind of analysis component. The replayed check reaches that refusal on its first attempt
(made to accept the non-ASCII schema, it failed with "attempt 0 SUCCEEDED"), and its
`_sustained_error_code` helper then sleeps 20 s after each attempt, which exceeds the harness's
60 s per-check cap on its own; answering a different error code left the verdict byte-identical,
so that cost does not depend on what this emulator answers.

