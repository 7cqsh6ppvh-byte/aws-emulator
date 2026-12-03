Issue-Source: trace-sweep-divergence
Issue-Trace: rum-app-monitor-full-configuration
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rum-app-monitor-full-configuration rum-basic-app-monitor-lifecycle
Issue-Shape-Id: com.amazonaws.rum#RUM
Issue-Key: rum|GetAppMonitor|2xx->2xx|$.AppMonitor.DataStorage.CwLog.CwLogGroup
Issue-Commit: 3853897b7abf9690bc2cbdf250a2d4d63438cce6

# GetAppMonitor's vended CwLogGroup still fails the corpus binding after three closed fixes

## Resolution (cause declined: a per-run, service-drawn vended log-group name)

The one cause is DECLINED, not implemented: the emulator's behaviour is already the rule, and
the step's expectation is the name ONE recorded run's service drew.

`CwLog$CwLogGroup` is an unconstrained `String` in the model (no `@pattern`, no `@length`),
documented only as "The name of the log group where the copies are stored", so what is pinned
is the name's family and its invariants, not its text. This service already satisfies every
one of them: the name is the vended-logs prefix, the monitor's own name and a part the service
draws once for that monitor (`state.rs` `mint_cw_log_group`), held on the record
(`AppMonitorRecord::vended_log_group`), provisioned in CloudWatch Logs under exactly that name
(`state/cw_log_delivery.rs` `provision_log_group`), and read back through the single projection
`GetAppMonitor` answers from — so every read of a monitor reports the one name its group
exists under, and no two monitors share one. The part the service draws is therefore a
server-generated per-run value of the modelled type: a different value in every run of the
same calls, and not reconstructible from anything the request carried or the read reports.
Nothing may derive it from the request or from a recording to make the comparison match.

Both hypotheses this report left open were tested against the replay in this checkout, and
neither is the cause:

- Hypothesis A (the name is not observable where the corpus captures it) is wrong. Reporting
  the stored name whatever `CwLogEnabled` says makes a THIRD step of these two fixtures
  diverge, i.e. the recorded session also reports `CwLog` without `CwLogGroup` for a monitor
  that keeps no copies. `AppMonitorRecord::cw_log_group()` returning `None` while delivery is
  off is the recorded behaviour and stays. There is also no other response the name could be
  captured from: `CreateAppMonitor` answers `Id` alone, `UpdateAppMonitor` answers an empty
  body and `AppMonitorSummary` carries no `DataStorage`
  (`smithy_query(query="operation", operation="CreateAppMonitor,UpdateAppMonitor")`), so
  `GetAppMonitor` of a monitor that keeps copies is the only place in this API where the group
  is observable at all — which is the step that diverges.
- Hypothesis B (the form is rejected) does not hold either: the replay answers identically for
  four different shapes of the service-chosen part — the 12-hex run in place, the monitor's
  creation instant in epoch milliseconds, a 36-character UUID, and a name carrying no monitor
  name at all. The key compares against one run's generated literal, so it stays failing by
  construction, as it did for the three earlier behaviours.

What the resolution adds instead are the two tests that pin the rule, in
`tests/all/vended_cw_log_group.rs` beside the suite that already pins the family, the stability
across reads and toggles, the per-monitor distinctness and the identity with the group
CloudWatch Logs holds: over a table of monitor-name shapes and both calls that turn delivery
on, two independent services driven through byte-identical calls in the same order vend
DIFFERENT names for the same monitor (which a part computed from the request could not do),
and the part a service chose cannot be read out of the monitor's name, its `Id` (with or
without its hyphens) or its `Created` instant.

> _Note: this issue was identified against the code base at commit `3853897b7abf9690bc2cbdf250a2d4d63438cce6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAppMonitor

## Description
ONE cause, in service `rum` (bootstrapped as service-com-amazonaws-rum-rum). It is the only wire divergence left in the whole corpus apart from the per-run/environment-only deltas described at the end of this description.

Cause 1 of 1: the vended CloudWatch Logs group name GetAppMonitor advertises as AppMonitor.DataStorage.CwLog.CwLogGroup is not a value the corpus's single `cw_log_group` binding for that app monitor resolves to, so every read of the monitor diverges on that one member (fixture rum-app-monitor-full-configuration, step task#2; same cluster also at rum-basic-app-monitor-lifecycle#task#4).

AWS: Smithy (services/service-com-amazonaws-rum-rum/smithy-model/com-amazonaws-rum-rum.json): GetAppMonitor -> AppMonitor$DataStorage -> DataStorage$CwLog -> CwLog$CwLogGroup is a plain String with NO @pattern and NO @length, documented "The name of the log group where the copies are stored"; CwLog$CwLogEnabled is "Indicated whether the app monitor stores copies of the data that RUM collects in CloudWatch Logs". Everything beyond that is recorded behavior only: RUM vends exactly ONE log group per app monitor, under the vended-logs prefix `/aws/vendedlogs/RUMService_` followed by the monitor's own name and a service-chosen part, and the corpus keeps that whole name as a single normalized binding `{{cw_log_group}}` — one value per monitor, so every response of the recorded session that surfaces the group for that monitor carries the SAME string, and that string names the group CloudWatch Logs actually holds. The recorded literal is a generated per-run value and is NOT the requirement; the requirements are (i) the name belongs to the vended-logs family above, (ii) one monitor has exactly one such name, reported identically by every response that surfaces it, and (iii) the binding is OBSERVABLE at the point of the session where the corpus captures it, which is what lets the recording resolve one value and compare every later read against it.

Emulator: status is 200 on both sides and the rest of the AppMonitor body matches; the replay reports `$.AppMonitor.DataStorage.CwLog.CwLogGroup: value_mismatch (expected '{{cw_log_group}}', got '/aws/vendedlogs/RUMService_sim2real-probe-rum-rum-fullcfg-d17644086a3d3dbe6c09')`. Two facts about that line matter. First, the expected side is still the RAW, UNRESOLVED binding: nothing the emulator answered during the replay ever bound `cw_log_group`, so the corpus never obtained a value to compare against, as opposed to obtaining one that differed. Second, the actual side is a name this service mints locally: CW_LOG_GROUP_PREFIX + the app monitor's name + twelve lowercase hex characters concatenated with no separator (state.rs CW_LOG_GROUP_PREFIX / CW_LOG_GROUP_SUFFIX_LEN = 12, mint_cw_log_group(), cw_log_group_name()), a width the code's own comment calls "this emulator's own". Across two replay runs of this same fixture the monitor name part is stable and only those twelve hex characters change, confirming the split.

This cluster has now been filed and closed three times without the step moving: 20261030T003813Z-rum-getappmonitor-advertises-a-vended-cwloggroup-derived-only-from.md, 20261031T105414Z-rum-reads-report-emulator-minted-values-instead-of.md (Cause 1) and 20261119T125459Z-rum-service-derived-response-fields-diverge-from-aws.md (Cause 1) — all resolved, and the divergence detail is character-for-character the same shape as in those runs. The earlier rounds made the name STABLE (minted once, held on AppMonitorRecord::vended_log_group, provisioned in CloudWatch Logs, read back through AppMonitorRecord::cw_log_group) — which the current code does — and that did not satisfy the binding, so a fourth re-shaping of the suffix alone should not be assumed to be the fix either. Two candidates remain, both checkable in this checkout:
Hypothesis A (neither the model nor the recording states it): the name is never observable at the point the corpus captures it. AppMonitorRecord::cw_log_group() (state.rs:962-965) returns None whenever cw_log_enabled is false, so the vended name the record already holds for EVERY monitor (delivery on or off, by that field's own doc comment) is invisible to a reader until delivery is turned on; the projection that GetAppMonitor answers from (state.rs:1020-1024, cw_log_group: self.cw_log_group()) therefore omits the member on any read taken while CwLogEnabled is false. If the corpus captures `cw_log_group` from such a read — rum-basic-app-monitor-lifecycle turns delivery on by UpdateAppMonitor before the diverging task#4 read — the binding has nothing to bind and stays raw for every later comparison, including the one in the other fixture.
Hypothesis B (likewise stated nowhere): the FORM is rejected. The service-chosen part is a bare 12-hex run glued straight onto the monitor name, so a name AWS vended for a monitor and a name this emulator vends for it are not members of one family, and a corpus binding that is resolved by recognising that family never resolves.

Why: CwLogGroup is the only handle a client has on where its RUM telemetry copies land — it is what a client tails (logs:DescribeLogStreams / GetLogEvents / FilterLogEvents), sets retention on, or reads a resource policy from. A client that reads it from one response and uses it later must get the one group RUM vended for that monitor; a name of a different family, or a response that omits the name for a monitor whose group the service has already chosen, leaves the app monitor's log destination uncorrelatable and unassertable, and makes every automated check of "the advertised group is the group that exists" fail.

Fix: the app monitor's vended-log-group state and the single projection that puts it on the wire — services/service-com-amazonaws-rum-rum/src/state.rs (CW_LOG_GROUP_PREFIX and CW_LOG_GROUP_SUFFIX_LEN; ComAmazonawsRumRumState::mint_cw_log_group(); cw_log_group_name(); AppMonitorRecord::vended_log_group / AppMonitorRecord::cw_log_group(); the DataStorage/CwLog arm of AppMonitorRecord::to_app_monitor()) — plus the CwLogGroup read in the GetAppMonitor handler that goes through it. Whatever name is settled on must remain the one stored value that is both advertised and provisioned, and it must be surfaced wherever the recorded session reads it, so that one value per monitor is observable and stable. Do not hard-code any recorded literal. Re-replay BOTH fixtures named under Traces before submitting: the step only closes when the expected side of that key resolves to a real value and matches.

NOT part of this cause, and deliberately excluded so no one chases them (they are also why this issue bundles one cause and not two): the third mismatched step, rum-page-view-event-is-returned-by-get-app-monitor-data#task#3 on GetAppMonitorData, now diverges inside $.Events[0] only in (a) `event_timestamp` (expected 1793914958000, got 1796040534000) and `batch_id` (expected 2a526089-0dda-4c57-a64c-441ba0255536, got 134cd5af-8c4f-4e84-8b46-b64954d400d5), both of which the handler echoes verbatim from the replayed PutRumEvents request (RumEvent$timestamp and PutRumEventsRequest$BatchId) and both of which took DIFFERENT actual values in the previous replay run while the expected stayed at the recorded literal — per-run request values, not emulator behavior; and (b) the metadata members the service adds at ingestion, `subdivisionCode`/`localityName` (expected OR/Boardman, got WA/Seattle, countryCode US on both sides), whose values the real service resolves from the caller's address and which this emulator necessarily reports as one fabricated constant (state/caller_location.rs OBSERVED_CALLER_LOCATION). Their PRESENCE is the requirement and is satisfied; the recorded values are the recording run's own location. `log_stream`, `metadata`/`metadata_keys` ordering and the enriched fields filed in 20261119T125459Z and 20261127T033530Z now match.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (branch issues/finder-wi-f5456300934b4079a151913a0ff9113e-1796039636209): 47 fixtures replayed, 283 steps, 280 passed, 3 mismatched, 0 errored, 0 blocked, score_pct 98.9, bootstrap_signal false, emulator_up true (/__admin/health answered 200 and the :39153 data listener accepts). 2 divergence clusters, neither carrying a stub_path or an owned_by.

This cause — cluster divergence_key `service=rum|GetAppMonitor|status=200->200|keys=$.AppMonitor.DataStorage.CwLog.CwLogGroup`, verdict mismatch, expected_status 200, actual_status 200, affected_count 2:
  rum-app-monitor-full-configuration#task#2 (representative)
  rum-basic-app-monitor-lifecycle#task#4
  detail: $.AppMonitor.DataStorage.CwLog.CwLogGroup: value_mismatch (expected '{{cw_log_group}}', got '/aws/vendedlogs/RUMService_sim2real-probe-rum-rum-fullcfg-d17644086a3d3dbe6c09')
  Expected side = the corpus's unresolved vended-log-group binding (it resolved to no value at all during this replay). Actual side = the locally minted name. Comparing with the same cluster's detail from the previous two replay runs ('...-d17644086394ef43fb48', '...-d1764408975138b88884'), the stable part is the app monitor name `sim2real-probe-rum-rum-fullcfg-d1764408` and the varying part is exactly 12 lowercase hex characters.

Code read in this checkout, for orientation (file:line, no patch implied):
  services/service-com-amazonaws-rum-rum/src/state.rs:137-157 — CW_LOG_GROUP_PREFIX = "/aws/vendedlogs/RUMService_", CW_LOG_GROUP_SUFFIX_LEN = 12 ("the WIDTH is this emulator's own").
  services/service-com-amazonaws-rum-rum/src/state.rs:962-965 — AppMonitorRecord::cw_log_group(): `self.cw_log_enabled.then(|| self.vended_log_group.clone())`, i.e. None while delivery is off.
  services/service-com-amazonaws-rum-rum/src/state.rs:880-895 — AppMonitorRecord::vended_log_group, held for every monitor whatever cw_log_enabled says.
  services/service-com-amazonaws-rum-rum/src/state.rs:1020-1024 — the DataStorage/CwLog projection GetAppMonitor answers from.
  services/service-com-amazonaws-rum-rum/src/state.rs:1433-1441 and :2817-2819 — mint_cw_log_group() and cw_log_group_name() (prefix + monitor name + suffix, no separator).
  services/service-com-amazonaws-rum-rum/src/state/cw_log_delivery.rs:212-235 — provision_log_group(), which creates the group under that same stored name.

Already-closed issues covering this same cluster without resolving it: 20261030T003813Z-rum-getappmonitor-advertises-a-vended-cwloggroup-derived-only-from.md, 20261031T105414Z-rum-reads-report-emulator-minted-values-instead-of.md, 20261119T125459Z-rum-service-derived-response-fields-diverge-from-aws.md. The one open RUM issue, 20261127T153835Z-rum-putrumevents-refusals-diverge-a-pattern-breaking-id.md, is about PutRumEvents refusal status/class and does not mention DataStorage.CwLog.CwLogGroup.

## Steps to Reproduce
Replay the two fixture steps named in Issue-Trace/Issue-Step and Issue-Trace-Ids: rum-app-monitor-full-configuration#task#2 and rum-basic-app-monitor-lifecycle#task#4.

Manual, full-configuration shape:
1. CreateAppMonitor(Name=<m>, Domain="example.com", CwLogEnabled=true, AppMonitorConfiguration={...}).
2. GetAppMonitor(Name=<m>) and read AppMonitor.DataStorage.CwLog.CwLogGroup.
   Observed: `/aws/vendedlogs/RUMService_<m><12 lowercase hex>` — a name the corpus's single `cw_log_group` binding for <m> never resolves to (the expected side of the comparison stays the literal '{{cw_log_group}}').
   Expected: the vended log-group name RUM advertises for <m> — one value per monitor, of AWS's vended-logs family, identical in every response that surfaces it, and naming a group logs:DescribeLogGroups finds.

Manual, lifecycle shape (the second step of the cluster, and the one Hypothesis A turns on):
1. CreateAppMonitor(Name=<m>, Domain="example.com", CwLogEnabled=false).
2. GetAppMonitor(Name=<m>): observe DataStorage.CwLog = {CwLogEnabled:false} with NO CwLogGroup, although the record already holds a vended name for <m>.
3. UpdateAppMonitor(Name=<m>, CwLogEnabled=true); GetAppMonitor(Name=<m>) again and compare the CwLogGroup to what step 2 reported — the session has to be able to learn ONE value for <m> and see it again unchanged.
4. logs:DescribeLogGroups(logGroupNamePrefix=the advertised name) must find exactly that group.

Do not assert any recorded literal: the service-chosen part of the name is generated per run. The acceptance test is the replay — the step closes only when the expected side of $.AppMonitor.DataStorage.CwLog.CwLogGroup resolves to a value and that value equals what the emulator answers in BOTH fixtures.
