Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: networkflowmonitor.stop-data-query-malformed-query-id-rejected networkflowmonitor.stop-query-workload-insights-top-contributors-data-malformed-query-id-rejected networkflowmonitor.stop-workload-insights-query-malformed-id-rejected networkflowmonitor.stop-query-workload-insights-top-contributors-malformed-query-id-rejected networkflowmonitor.stop-query-monitor-top-contributors-non-uuid-query-id-rejected
Issue-Shape-Id: com.amazonaws.networkflowmonitor#NetworkFlowMonitor
Issue-Key: networkflowmonitor.stop-data-query-malformed-query-id-rejected|_refusal#11|AssertionError|raise AssertionError("the call was accepted; a refusal was expected")
Issue-Key: networkflowmonitor.stop-query-workload-insights-top-contributors-data-malformed-query-id-rejected|_code_and_message#7|AssertionError|raise AssertionError(f"StopQueryWorkloadInsightsTopContributorsData with a malformed query id was accepted: {reply!r}")
Issue-Key: networkflowmonitor.stop-workload-insights-query-malformed-id-rejected|_refused#10|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {out!r}")
Issue-Key: networkflowmonitor.stop-query-workload-insights-top-contributors-malformed-query-id-rejected|_code_and_message#7|AssertionError|raise AssertionError(f"StopQueryWorkloadInsightsTopContributors with a malformed query id was accepted: {reply!r}")
Issue-Key: networkflowmonitor.stop-query-monitor-top-contributors-non-uuid-query-id-rejected|_refusal#7|AssertionError|raise AssertionError(f"the stop was expected to be refused but was accepted: {answer!r}")
Issue-Commit: 01697933fd68a27f7e56a11dec0ac9aac2564274

# networkflowmonitor StopQuery* accepts a non-UUID queryId with an empty 200 instead of refusing its form with ValidationException

> _Note: this issue was identified against the code base at commit `01697933fd68a27f7e56a11dec0ac9aac2564274`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopQueryWorkloadInsightsTopContributorsData

## Description
All three StopQuery* operations of this service check the FORM of the queryId before they do anything else: an id that is not a UUID is refused with HTTP 400 ValidationException quoting the id, while a UUID-shaped id is accepted and answers an empty 200 (even for a query that already finished, or one the service holds no record of). The emulator performs NO queryId form check at all any more: every Stop* handler cancels whatever it can resolve and unconditionally answers the modelled empty 200, so a malformed id is silently accepted. 3 causes follow, one per operation (one per handler file).

Note on an existing open issue: 20261128T005410Z-networkflowmonitor-stopquery-looks-a-malformed-query-id-up.md reports the EARLIER form of this defect on two of these operations (the emulator refused a malformed id with ValidationException but with the sentence "There's no query with id {<queryId>}"). It does not cover what the checks now observe: there is no refusal at all, the call is accepted with HTTP 200, and the third operation (StopQueryMonitorTopContributors) is not named there either. The requirement is the same in both: refuse the malformed FORM with AWS's sentence.

Cause 1 of 3: StopQueryWorkloadInsightsTopContributorsData accepts a non-UUID queryId.
  AWS:      Smithy: StopQueryWorkloadInsightsTopContributorsData binds DELETE /workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}; queryId is a @required httpLabel targeting plain String with NO @pattern, output is memberless with code 200 (defaulted), and ValidationException (httpError 400) is modelled while ResourceNotFoundException is NOT — so the UUID rule is recorded behavior only. Recorded response for an id that is not a UUID: HTTP 400, code ValidationException, message "String [{<queryId>}] is not a valid UUID". Fixed text: "String [{" and "}] is not a valid UUID"; the single variable part is the rejected queryId copied verbatim from the request, inside the literal braces AWS wraps it in (AWS may append its per-request " (Service: ..., Status Code: ..., Request ID: ...)" trailer, which is not part of the requirement). A well-formed UUID in the same request IS accepted with an empty 200, and a dashed 36-character id whose last digit is not hex is refused the same way — the form is checked, not the length. The refusal has no effect on the scope's other queries: a query that had completed stays SUCCEEDED and its results stay readable, and stopping THAT query by its real UUID answers 200.
  Emulator: HTTP 200 with an empty body for 'query-7f3c-not-uuid' and for a non-hex 36-character id alike — no refusal, no ValidationException. The handler validates only the scopeId form and then calls state.stop_query(..) for any queryId.
  Why:      a caller is told its stop succeeded when the id it sent could never name a query. A client bug (a truncated or mis-typed id, an id from another id space) is swallowed silently instead of surfacing as the 400 AWS answers with, and any client or test branching on the ValidationException/'not a valid UUID' sentence never takes that branch against the emulator.
  Fix:      the queryId validation in the StopQueryWorkloadInsightsTopContributorsData handler (services/service-com-amazonaws-networkflowmonitor-networkflowmonitor/src/ops/stop_query_workload_insights_top_contributors_data.rs, handle() around lines 155-197: the scopeId form check is there, the queryId form check is missing) — check the UUID form and emit the quoted-id ValidationException before touching the store; keep the empty 200 for a UUID-shaped id that resolves to nothing.
  Traces:   networkflowmonitor.stop-data-query-malformed-query-id-rejected, networkflowmonitor.stop-query-workload-insights-top-contributors-data-malformed-query-id-rejected.

Cause 2 of 3: StopQueryWorkloadInsightsTopContributors accepts a non-UUID queryId.
  AWS:      Smithy: StopQueryWorkloadInsightsTopContributors binds DELETE /workloadInsights/{scopeId}/topContributorsQueries/{queryId}; queryId again a @required httpLabel of plain String with no @pattern, memberless output with 200, ValidationException (400) modelled, ResourceNotFoundException not modelled. Recorded response for a non-UUID id: HTTP 400, ValidationException, message "String [{<queryId>}] is not a valid UUID" — the same fixed template with the request's own id as its only variable part. A UUID-shaped id in the same request is accepted with an empty 200, and a 36-character dashed id with one non-hex digit is refused like any other malformed id.
  Emulator: HTTP 200 with an empty body (one check captured the full 200 ResponseMetadata) for 'not-a-query-id', for a generated non-UUID name, and for the non-hex 36-character id.
  Why:      as cause 1, on the non-data workload-insights family.
  Fix:      the queryId validation in the StopQueryWorkloadInsightsTopContributors handler (src/ops/stop_query_workload_insights_top_contributors.rs), same ordering: form before store.
  Traces:   networkflowmonitor.stop-workload-insights-query-malformed-id-rejected, networkflowmonitor.stop-query-workload-insights-top-contributors-malformed-query-id-rejected.

Cause 3 of 3: StopQueryMonitorTopContributors accepts a non-UUID queryId.
  AWS:      Smithy: StopQueryMonitorTopContributors binds DELETE /monitors/{monitorName}/topContributorsQueries/{queryId}, @idempotent; monitorName is a @required httpLabel of ResourceName (length 1..255, pattern ^[a-zA-Z0-9_.-]+$) and queryId a @required httpLabel of plain String with no @pattern; memberless output with code 200, ValidationException (400) modelled, ResourceNotFoundException not modelled. Recorded behavior: a UUID-shaped queryId is accepted with an empty 200 even for a monitor name the account has never created, while an id that is not a UUID — a short 'q'+12 hex id, a 33-character undashed id, or a dashed 36-character id with a non-hex digit — is refused with HTTP 400 ValidationException "String [{<queryId>}] is not a valid UUID" (same fixed text, the rejected id from the request as the only variable part).
  Emulator: HTTP 200 with an empty body for all three malformed ids; the handler (handle() at lines 148-179) validates nothing about queryId and calls state.stop_query(..) directly.
  Why:      as cause 1. Here it is the clearest: the operation's form check is the ONLY thing that can refuse a bad id, because the operation refuses nothing about the monitor either, so with it missing every input whatsoever answers 200.
  Fix:      the queryId validation in the StopQueryMonitorTopContributors handler (src/ops/stop_query_monitor_top_contributors.rs). Best placed as one shared UUID-form check in crate::state used by all three Stop* handlers, so the three cannot drift apart again.
  Traces:   networkflowmonitor.stop-query-monitor-top-contributors-non-uuid-query-id-rejected.

## Evidence
Replay of behavioral suite simparity-behavioral-aws-v1 against the emulator built from this checkout; service heading networkflowmonitor, 5 failing checks, all verdict=mismatch. In every case the assertion fired because the call was ACCEPTED where a refusal was expected:

1) networkflowmonitor.stop-data-query-malformed-query-id-rejected (StopQueryWorkloadInsightsTopContributorsData, queryId='query-7f3c-not-uuid', after a real scope reached SUCCEEDED and a real query reached SUCCEEDED)
   expected: ('ValidationException', 'String [{query-7f3c-not-uuid}] is not a valid UUID') at HTTP 400
   actual:   HTTP 200, empty body -> AssertionError: "the call was accepted; a refusal was expected"

2) networkflowmonitor.stop-query-workload-insights-top-contributors-data-malformed-query-id-rejected (same operation, generated malformed id, and a dashed 36-char id ending in 'z')
   expected: ('ValidationException', 'String [{<id>}] is not a valid UUID')
   actual:   AssertionError: "StopQueryWorkloadInsightsTopContributorsData with a malformed query id was accepted: {}" (empty 200). The neighbouring call with a UUID-shaped id answered 200 as AWS does, so only the malformed branch diverges.

3) networkflowmonitor.stop-workload-insights-query-malformed-id-rejected (StopQueryWorkloadInsightsTopContributors, queryId='not-a-query-id')
   expected: ('ValidationException', 'String [{not-a-query-id}] is not a valid UUID')
   actual:   AssertionError: "the call was expected to be refused but returned {'ResponseMetadata': {... 'HTTPStatusCode': 200 ... 'content-length': '2' ...}}"

4) networkflowmonitor.stop-query-workload-insights-top-contributors-malformed-query-id-rejected (same operation, generated malformed id and non-hex 36-char id)
   expected: ('ValidationException', 'String [{<id>}] is not a valid UUID')
   actual:   AssertionError: "StopQueryWorkloadInsightsTopContributors with a malformed query id was accepted: {}"

5) networkflowmonitor.stop-query-monitor-top-contributors-non-uuid-query-id-rejected (StopQueryMonitorTopContributors, three malformed ids: 'q'+12 hex, 32 hex + 'z', dashed 36-char with a non-hex last digit)
   expected: ('ValidationException', 'String [{<id>}] is not a valid UUID') for each
   actual:   AssertionError: "the stop was expected to be refused but was accepted: {}" on the first malformed id; the UUID-shaped control call answered 200 as AWS does.

The ids above are each check's own input: the requirement is the fixed template "String [{" + <the queryId from the request> + "}] is not a valid UUID" at HTTP 400 with code ValidationException, with the rejected id echoed verbatim.

Source evidence (services/service-com-amazonaws-networkflowmonitor-networkflowmonitor/src/ops/): stop_query_workload_insights_top_contributors_data.rs handle() checks only is_scope_id(input.scope_id) and then calls state.stop_query(..) for any query_id; stop_query_monitor_top_contributors.rs handle() checks nothing at all before state.stop_query(..). Model evidence (smithy-model/com-amazonaws-networkflowmonitor-networkflowmonitor.json): on all three operations queryId is {target: String, httpLabel: true, required: true} with no pattern, output is memberless with http code 200 (defaulted), and the modelled client errors include ValidationException (400) but not ResourceNotFoundException.

## Steps to Reproduce
1. Boot the emulator built from this checkout and point a NetworkFlowMonitor client at it.
2. CreateScope over this account/Region and poll GetScope until status SUCCEEDED, then StartQueryWorkloadInsightsTopContributorsData over a window inside the last 7 days and poll until SUCCEEDED (so the scope has a real, finished query).
3. StopQueryWorkloadInsightsTopContributorsData(scopeId=<that scope>, queryId='query-7f3c-not-uuid') -> emulator answers HTTP 200 with an empty body; AWS answers HTTP 400 ValidationException 'String [{query-7f3c-not-uuid}] is not a valid UUID'. Repeat with str(uuid4())[:-1]+'z' for the same divergence.
4. StopQueryWorkloadInsightsTopContributors(scopeId=<any UUID-shaped scope id>, queryId='not-a-query-id') -> emulator 200; AWS 400 ValidationException 'String [{not-a-query-id}] is not a valid UUID'.
5. StopQueryMonitorTopContributors(monitorName='sim2real-nfm-stopq-x', queryId='q'+uuid4().hex[:12]) -> emulator 200; AWS 400 ValidationException with the same quoted-id sentence. Also try uuid4().hex+'z' and str(uuid4())[:-1]+'z'.
6. Confirm the neighbours AWS allows are unchanged by the fix: each Stop* with a well-formed UUID answers an empty 200 (even for an unknown monitor/scope or an already-finished query), the finished query still reads SUCCEEDED after a refused stop, and its results are still served.
7. Re-replay the five checks listed in trace_ids.
