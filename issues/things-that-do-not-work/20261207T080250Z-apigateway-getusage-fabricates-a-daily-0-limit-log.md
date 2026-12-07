Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway.usage-plan-quota-period-and-get-usage apigateway.usage-plan-quota-period-reset-window apigateway.usage-plan-quota-tracking
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway.usage-plan-quota-period-and-get-usage|run#15|AssertionError|assert key_id not in initial.get("items", {}), (
Issue-Key: apigateway.usage-plan-quota-period-reset-window|run#18|AssertionError|assert key_id not in usage["items"], f"expected no usage entry yet, got {usage['items'][key_id]!r}"
Issue-Key: apigateway.usage-plan-quota-tracking|run#32|AssertionError|assert other_key_id not in combined_items, (
Issue-Commit: 55b49505570b3fbb1cfe97d232a757931f3e292e

# apigateway GetUsage fabricates a daily [0, limit] log for every API key the plan meters, so a key with no recorded usage is reported as metered data

> _Note: this issue was identified against the code base at commit `55b49505570b3fbb1cfe97d232a757931f3e292e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetUsage

## Description
One net-new root cause (Cause 1 of 1). The suite marks none of the three failing checks ALREADY FILED or OWNED, and no open issue carries their replay keys. Related but NOT covering: open issue 20261121T160140Z-apigateway-a-cloudformation-provisioned-usage-plan-never-meters.md is about the execute-api data plane never admitting/metering a keyed invoke (a different surface, and its check is marked OWNED in this run), and fixed issue 20261113T080205Z-apigateway-3-net-new-causes-in-usage-plan.md covered GetUsage's 90-day/unknown-key refusal wording and an UpdateUsagePlan quota repoint discarding a recorded remaining. This is not a refusal regression (GetUsage answers 200 here, so no REOPENS applies), but note that the check apigateway.usage-plan-quota-period-reset-window — one of that fixed issue's traces — now fails EARLIER than the assertion it fixed, on the index of keys the report carries.

Cause 1 of 1: GetUsage indexes a synthesized daily log for every API key associated with the usage plan, including keys that have no usage data at all.

AWS: Smithy: GetUsage (GET /usageplans/{usagePlanId}/usage, 200; startDate/endDate @required httpQuery; optional keyId httpQuery; output shape Usage with member items, jsonName "values", target MapOfKeyUsages). Usage$items is documented as "The usage data, as daily logs of used and remaining quotas, over the specified time interval indexed over the API keys in a usage plan... the daily log entry is of the format [used quota, remaining quota]" — i.e. the map is indexed over the keys the report HAS usage data for, not over the plan's association list. Recorded behavior: a daily usage record is created LAZILY — by a metered request through the data plane, or by an administrative UpdateUsage (PATCH /usageplans/{usagePlanId}/keys/{keyId}/usage, "grants a temporary extension to the remaining quota") write. Creating a UsagePlanKey association alone creates no record, so immediately after CreateApiKey + CreateUsagePlanKey a GetUsage over today..today answers 200 with usagePlanId/startDate/endDate echoed and that key id ABSENT from items (an empty map when no key of the plan has a record). Once UpdateUsage replace /remaining=<R> is applied, and only then, that key appears with today's entry [0, <R>], and a second same-day UpdateUsage updates that one entry rather than appending. Keys of the same plan that were never touched remain absent, so items tells a caller exactly which keys have usage data.

Emulator: every key the plan meters is indexed unconditionally with one [used, remaining] entry per day of the interval, computed from the plan's current quota. A freshly associated key with no traffic and no UpdateUsage write is reported as items[<keyId>] = [[0, 1000]] (0 used, remaining = the plan's quota limit) instead of being absent, and a never-touched second key of the same plan is indexed alongside the key that does have a record (observed items keys = both key ids). The quota limit value in the fabricated row is per-run; the defect is that a row exists at all.

Why: items is how a client learns WHICH keys have usage in an interval. A caller that iterates items, or tests membership of a key id, is told every associated key has a daily usage record and is handed a fabricated remaining equal to the plan's present limit. Metering dashboards and quota-governance tooling cannot distinguish "this key has sent nothing / has no record" from "this key has a record of zero used", and a per-key record that AWS has not created yet cannot be rewritten by a later plan edit the way a real one is, so the two also drift. It also inverts the lazy-creation contract that makes UpdateUsage observable: the write that is supposed to CREATE today's entry changes a row the emulator already published.

Fix: the GetUsage handler's index of reported keys (and the shared daily-log read it calls) in the apigateway service crate — the report must index only the (usage plan, API key) pairs that actually hold usage data over the requested interval (a recorded per-day count or a grant covering a day in the interval), and omit a metered key that holds neither; the plan's key associations must not by themselves synthesize a row. The paging over keys must page that same set, so position/limit walk only keys that are reported.

Traces: apigateway.usage-plan-quota-period-and-get-usage, apigateway.usage-plan-quota-period-reset-window, apigateway.usage-plan-quota-tracking. Emulator code: services/service-com-amazonaws-apigateway-backplanecontrolservice/src/ops/get_usage.rs:121-146 (metered_key_ids returns every association) and :209-246 ("every one of them carries a daily log, whether or not it sent anything over the interval"), feeding services/service-com-amazonaws-apigateway-backplanecontrolservice/src/state/usage.rs:358-378 (daily_usage emits [used, remaining] for every day regardless of whether a log exists) via remaining_quota (same file, 331-347, which falls back to the plan's window budget).

## Evidence
Cause 1 — three checks, same divergence.

apigateway.usage-plan-quota-period-and-get-usage (mismatch), suite detail verbatim:
  AssertionError: expected NO usage entry for a freshly-attached key with no traffic or administrative write, got [[0, 1000]]
  Sequence: CreateApiKey(enabled=true) -> CreateUsagePlan(quota={limit:1000, period:DAY}, throttle={rateLimit:50, burstLimit:100}) -> CreateUsagePlanKey(keyType=API_KEY) -> GetUsage(usagePlanId, keyId, startDate=today, endDate=today).
  Expected (AWS): 200 with usagePlanId/startDate/endDate echoed and the key id NOT present in items.
  Actual: 200 with items[<keyId>] = [[0, 1000]]. 1000 is the plan's quota limit from this run — a per-run value; the requirement is the ABSENCE of the entry.

apigateway.usage-plan-quota-period-reset-window (mismatch), suite detail verbatim:
  AssertionError: expected no usage entry yet, got [[0, 1000]]
  Same shape: CreateUsagePlan(quota={limit:1000, period:DAY}) -> CreateApiKey -> CreateUsagePlanKey -> GetUsage(today..today) must index nothing for the key; the emulator indexes [[0, 1000]]. The check then goes on to grade the UpdateUsage grant and the quota repoint (the subject of fixed issue 20261113T080205Z), which this earlier failure now prevents from being reached.

apigateway.usage-plan-quota-tracking (mismatch), suite detail verbatim:
  AssertionError: expected GetUsage to report a usage entry ONLY for the key that actually has one — a never-touched key under the same plan must not be conflated with another key's record, got items keys=['e63zaeb715', 'x35eu813ke']
  Sequence: a plan with quota={limit:1000, period:DAY} bound to a deployed stage; key A associated and given UpdateUsage replace /remaining=10 then =5 (both graded correctly: one entry for today, remaining 5); then key B is created and associated and NOTHING else is done to it; GetUsage(usagePlanId, startDate=today, endDate=today).
  Expected (AWS): items contains A only, with its single [0, 5] entry; B is absent.
  Actual: items contains both A and B. The two ten-character ids are per-run values, not requirements.

Not requirements: the plan/key ids, the generated names, the quota limit numbers of any one run and today's date. The requirements are that GetUsage answers 200 with usagePlanId/startDate/endDate echoed, that items indexes ONLY keys holding usage data for the interval, that each indexed entry is [used quota, remaining quota], and that an UpdateUsage /remaining write is what first creates (and thereafter updates, not appends) the day's entry.

## Steps to Reproduce
Re-replay the three checks listed in trace_ids against a booted emulator. Self-contained sequence:
1. apigateway CreateApiKey(name=<unique>, enabled=true) — take keyId A.
2. apigateway CreateUsagePlan(name=<unique>, quota={limit:1000, period:DAY}, throttle={rateLimit:50, burstLimit:100}) — take usagePlanId P.
3. apigateway CreateUsagePlanKey(usagePlanId=P, keyId=A, keyType=API_KEY).
4. apigateway GetUsage(usagePlanId=P, keyId=A, startDate=<today>, endDate=<today>).
   Expect 200 with usagePlanId/startDate/endDate echoed and A ABSENT from items; observe items[A] = [[0, 1000]].
5. apigateway UpdateUsage(usagePlanId=P, keyId=A, patchOperations=[{op:replace, path:/remaining, value:"25"}]) — this is the write that must CREATE today's entry: expect items[A] to read [0, 25].
6. apigateway GetUsage(usagePlanId=P, keyId=A, startDate=<today>, endDate=<today>) — expect [0, 25] (this part already agrees once the entry exists).
7. apigateway CreateApiKey(name=<unique>, enabled=true) — key B; CreateUsagePlanKey(usagePlanId=P, keyId=B, keyType=API_KEY); do nothing else with B.
8. apigateway GetUsage(usagePlanId=P, startDate=<today>, endDate=<today>) (no keyId, so the whole plan).
   Expect items to contain A only; observe items containing both A and B, B carrying a fabricated [[0, <plan limit>]] row.
