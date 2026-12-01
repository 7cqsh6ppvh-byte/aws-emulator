Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehubv2-test-sources-filter-and-partial-removal
Issue-Step: task#13
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehubv2-test-sources-filter-and-partial-removal
Issue-Shape-Id: com.amazonaws.resiliencehubv2#NGRHServiceCore
Issue-Key: resiliencehubv2|ListTestSources|2xx->2xx|$.testSources[*]
Issue-Key: resiliencehubv2|ListTestSources|2xx->2xx|$.testSources[*].observabilityAlarm
Issue-Commit: f6c9a2eb88f8122ee43181bb1ad79e1e77bf2dba

# resiliencehubv2 ListTestSources keeps reporting a removed test source

> _Note: this issue was identified against the code base at commit `f6c9a2eb88f8122ee43181bb1ad79e1e77bf2dba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTestSources

## Description
ListTestSources reports a test's monitoring-source set that is STALE: a source that the fixture removed from the test earlier in the same session is still reported, both by an unfiltered listing and by a listing filtered with `type=SUCCESS_CRITERIA`. Two causes, both on the same test of the same service, bundled because they are the same stale-source-set fault observed through two different listings.

Cause 1 of 2: unfiltered ListTestSources reports a source the test no longer carries.
  AWS: Smithy: ListTestSources, GET /v2/tests/{testId}/sources, output `testSources` (TestSourceSummaryList, required, @length max 25) of the union TestSourceSummary — "A configured monitoring source returned by ListTestSources. Exactly one member is set." Documented as "Lists the monitoring sources attached to a test, optionally filtered by type." So the listing must report exactly the sources CURRENTLY attached: once the test's source set has been reduced (the service models DeleteTestSources, POST /v2/delete-test-sources, taking a `testSources` subset), a removed source is no longer a member of any later listing. Recorded behavior: at this step the recording returns HTTP 200 with a one-element `testSources` list whose single member is the observability alarm (`observabilityAlarm` set) — the success-criteria source configured earlier in the fixture is absent, because it was the subset that was removed.
  Emulator: HTTP 200, but `testSources` has TWO elements — `$.testSources[0]` is the success-criteria source that should be gone (so the asserted `$.testSources[0].observabilityAlarm` is missing from it) and the observability source is pushed down to `$.testSources[1]`, reported as an extra element. The status and the per-element shape are right; only the membership of the list is wrong.
  Why: a client that removes a monitoring source and then re-lists sees it still attached. It will refuse to re-add the replacement (the service caps a test at 5 sources and the emulator's PutTestSources refuses a put that would cross the ceiling with ServiceQuotaExceededException), will render a deleted alarm in a test's configuration, and cannot use the listing to confirm a removal — the one read-back AWS offers for it.
  Fix: the state that backs a test's source set, and the removal path that is supposed to write it — `services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/src/state.rs` (`TestSourceRecord`/`test.sources`) together with the DeleteTestSources handler. ListTestSources' own handler reads and filters the set correctly; it is reporting faithfully what was never removed. Hypothesis: `src/ops/delete_test_sources.rs` is still the scaffolded stub (its `handle` returns `Scaffolded::not_implemented("DeleteTestSources")`), so the removal step in this fixture never touched the store and every later listing shows the pre-removal set; that 501 is a separate, already-filed stub finding, and this issue is the listing divergence it leaves behind, which must be re-replayed once removal is implemented. No open issue covers these two list assertions.
  Traces: resiliencehubv2-test-sources-filter-and-partial-removal#task#13.

Cause 2 of 2: ListTestSources filtered by `type=SUCCESS_CRITERIA` reports the removed success-criteria source instead of an empty list.
  AWS: Smithy: ListTestSources input member `type` (TestSourceType, httpQuery "type", one of OBSERVABILITY | SUCCESS_CRITERIA) — "Filter sources by type." A filtered listing reports the subset of the CURRENT set carrying that type, and an empty subset is an empty `testSources` list (the member is required, so it is present and empty), not a 404 and not a stale entry. Recorded behavior: at this step the recording returns HTTP 200 with no `testSources` elements, because the test's only success-criteria source had been removed.
  Emulator: HTTP 200 with one element, `$.testSources[0]` carrying `successCriteriaAlarm` for the alarm that was removed — reported as an extra element against an empty expectation.
  Why: the type filter is the query a client uses to decide whether a test still has a pass/fail gate configured. The emulator answers "yes, a success-criteria alarm is configured" for a test that has none, so a client skips re-attaching the gate and a test run is evaluated against an alarm that no longer exists.
  Fix: same component as Cause 1 — the test's stored source set and its removal path in `src/state.rs` / the DeleteTestSources handler; the filtering in `src/ops/list_test_sources.rs` is applied as modeled and needs no change.
  Traces: resiliencehubv2-test-sources-filter-and-partial-removal#task#14.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200):

Cause 1 — fixture resiliencehubv2-test-sources-filter-and-partial-removal, step task#13, ListTestSources, verdict mismatch, expected status 200 / actual status 200:
  $.testSources[0].observabilityAlarm: missing (expected {'accountId': '000000000000', 'alarmArn': 'arn:aws:cloudwatch:<region>:<account>:alarm:<observability-alarm-name>', 'alarmName': '<observability-alarm-name>', 'region': '<region>'}, got None)
  $.testSources[1]: extra (expected None, got {'observabilityAlarm': {...same observability alarm..., 'createdAt': <timestamp>}})
  Read together: expected a 1-element list containing only the observability source; got a 2-element list whose first element is the success-criteria source that should have been removed.

Cause 2 — same fixture, step task#14, ListTestSources, verdict mismatch, expected status 200 / actual status 200:
  $.testSources[0]: extra (expected None, got {'successCriteriaAlarm': {'alarmArn': 'arn:aws:cloudwatch:<region>:<account>:alarm:<success-criteria-alarm-name>', 'alarmName': '<success-criteria-alarm-name>', 'region': '<region>', 'accountId': '<account>', 'createdAt': <timestamp>}})
  Expected an empty testSources list; got the removed success-criteria source.

(The ARNs, alarm names, account id, region and createdAt above are per-run values from the recording and are not themselves the requirement; the requirement is the MEMBERSHIP of the list — a removed source must not appear, and a filtered listing with no matching current source must return an empty testSources list. Per-element member shape and HTTP 200 already match.)

Model citations used: ListTestSources (http GET /v2/tests/{testId}/sources, input testId/serviceArn/type/maxResults/nextToken, output testSources required @length max 25), TestSourceSummary (union: successCriteriaAlarm | observabilityAlarm, "Exactly one member is set"), TestSourceType (OBSERVABILITY | SUCCESS_CRITERIA, "Filter sources by type"), DeleteTestSources (POST /v2/delete-test-sources, input testSources @length 1..5).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture resiliencehubv2-test-sources-filter-and-partial-removal, which creates a service and a test, attaches both a success-criteria alarm and an observability alarm to the test via PutTestSources, then removes only the success-criteria source.
3. Step task#13 — GET /v2/tests/{testId}/sources?serviceArn=<serviceArn> (no `type`): the emulator answers 200 with two testSources entries (success-criteria + observability) where the recording has one (observability only).
4. Step task#14 — GET /v2/tests/{testId}/sources?serviceArn=<serviceArn>&type=SUCCESS_CRITERIA: the emulator answers 200 with the removed success-criteria entry where the recording has an empty testSources list.
5. Both steps are reported as mismatch clusters by replay_wire_corpus; re-replay both after fixing the removal path to confirm.
