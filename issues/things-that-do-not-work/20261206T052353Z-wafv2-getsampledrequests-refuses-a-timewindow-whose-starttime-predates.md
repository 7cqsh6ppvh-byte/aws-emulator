Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: wafv2.sampled-requests-reflects-recent-window-only wafv2.e2e-logging-capture-then-teardown
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|GetSampledRequests|WAFInvalidParameterException
Issue-Commit: 443b594ad1a5601e29898cdcbda2e6c2003e49f6

# wafv2 GetSampledRequests refuses a TimeWindow whose StartTime predates the 3-hour horizon instead of clamping StartTime to now-3h (refusal must key off EndTime only)

> _Note: this issue was identified against the code base at commit `443b594ad1a5601e29898cdcbda2e6c2003e49f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSampledRequests

## Description
REOPENS 20261124T084356Z-wafv2-getsampledrequests-refuses-a-timewindow-reaching-back-past.md: its fix left the call refused.

Cause 1 of 1: GetSampledRequests refuses every request whose TimeWindow.StartTime is at or before the call instant minus three hours, even when EndTime is current, instead of accepting the call and raising StartTime to now-3h. The horizon test is applied to BOTH ends of the window (`window_outside_horizon` returns true if start <= now-3h OR end <= now-3h), so a window that merely reaches back too far is treated the same as a window that has aged out entirely.
Failing checks: wafv2.sampled-requests-reflects-recent-window-only, wafv2.e2e-logging-capture-then-teardown

AWS: a StartTime older than the three-hour sampling horizon is CLAMPED, not refused, as long as the window still ends inside the horizon. Smithy (services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model/com-amazonaws-wafv2-awswaf-20190729.json), GetSampledRequestsRequest$TimeWindow: "You can specify any time range in the previous three hours. If you specify a start time that's earlier than three hours ago, WAF sets it to three hours ago." The operation's own doc adds that the response's TimeWindow is "usually the time range that you specified", updated when the resource received 5,000 requests before the range elapsed — i.e. the response reports the range actually sampled. The model declares WAFInvalidParameterException (client, HTTP 400) for this operation, but for parameter faults (a malformed or unassociable ARN, an unrecognized parameter value); nothing in the model makes a too-old StartTime a refusal, and the member doc states the opposite outcome for exactly that input. So for TimeWindow={StartTime: now-10h, EndTime: now} AWS answers HTTP 200 with SampledRequests (possibly empty), PopulationSize, and TimeWindow.StartTime at approximately now minus three hours, EndTime as requested (bounded by the call instant); for TimeWindow={StartTime: now-3h, EndTime: now} the clamp is a no-op and the window is echoed. Recorded behavior only for the complementary refusal: the wire recording cited by the already-fixed 20261127T001031Z-wafv2-getsampledrequests-accepts-an-out-of-horizon-timewindow.md shows AWS answering HTTP 400, __type "WAFInvalidParameterException", message "Start time and end time must be strictly after current time - 3 hours" for a window whose ENDTIME is also at or before now-3h — a window that lies wholly outside the horizon and has nothing left to narrow. The two recordings reconcile on exactly that split: refuse when the window's END has aged out of the horizon, clamp when only its START has. Hypothesis: that is the front-end's rule — the refusal guards a window that can hold no samples at all, while the documented narrowing still applies to a window that ends now.

Emulator: both checks' calls are refused with HTTP 400, Error.Code "WAFInvalidParameterException", Error.Message "Start time and end time must be strictly after current time - 3 hours" (wholly fixed text — it interpolates no member name, instant, value or limit from the request or from state, so no part of it is a per-run value; that wording is correct for the wholly-out-of-horizon case and must be kept there). The refusal fires on the request alone, before the web ACL is resolved, because the horizon predicate ORs the two ends together: a StartTime of now-10h with EndTime=now is refused, and so is a StartTime computed as EndTime-3h a moment earlier, since the bound is strict and the few seconds that elapse before the request arrives push it to <= now-3h. The clamping AWS documents is implemented one function below (`sampled_window`, which raises start to at most the call instant and caps end into [start, now]) but is unreachable for precisely the inputs that need it, and it never raises start to now-3h either.

Why: a client that asks for "the whole sampling window" — the documented and natural way to retrieve every available sample, StartTime = now-3h, or a deliberately over-wide StartTime — gets a 400 instead of its samples, and the error class tells it that it passed a bad parameter when AWS treats that same parameter as valid and silently narrows it. Dashboards and audit tooling that pin StartTime once and then poll with a fresh EndTime never read a single sample, and a caller has no documented remedy to code against because the input it sent is the input AWS's own docs tell it to send. Conversely the refusal cannot be removed outright: a client that relies on the 400 to learn its window has aged out would then receive 200 with a silently substituted range.

Fix: the GetSampledRequests handler's window validation — narrow the out-of-horizon refusal so it fires only when the window's EndTime is not strictly after the call instant minus the sampling horizon (the window holds no retainable samples), and let a window that still ends inside the horizon through to the clamp, which must raise StartTime to now minus the sampling horizon (not merely cap it at the call instant) and report that clamped range in the response's TimeWindow. Keep WAFInvalidParameterException with AWS's existing fixed message for the wholly-out-of-horizon case, and keep the parameter faults the model names (malformed ARN, unknown Scope). File and line citations are under Evidence.

Traces: wafv2.sampled-requests-reflects-recent-window-only (the clamp leg: StartTime now-10h, EndTime now, expecting a response StartTime within 120s of now-3h); wafv2.e2e-logging-capture-then-teardown (the end-to-end logging/sampling leg, whose poll asks for StartTime = EndTime-3h and never gets past the refusal to assert the sample's COUNT action).

## Evidence
[error] wafv2.sampled-requests-reflects-recent-window-only
  botocore.errorfactory.WAFInvalidParameterException: An error occurred (WAFInvalidParameterException) when calling the GetSampledRequests operation: Start time and end time must be strictly after current time - 3 hours
  Call: GetSampledRequests(WebAclArn=<REGIONAL web ACL arn>, RuleMetricName='sample-rule', Scope='REGIONAL', TimeWindow={StartTime: now-10h, EndTime: now}, MaxItems=100)
  Expected (AWS, per GetSampledRequestsRequest$TimeWindow): HTTP 200; SampledRequests a list; response TimeWindow.StartTime clamped to ~now-3h (the check asserts it is within 120s of now-3h and more than 3600s from the requested now-10h).
  Actual (emulator): HTTP 400, Error.Code 'WAFInvalidParameterException', Error.Message 'Start time and end time must be strictly after current time - 3 hours' (entirely fixed text; no request- or state-derived substitution, no per-run value).
  The positive control in the same check — StartTime now-1h, EndTime now — succeeds and is echoed unchanged, so only the out-of-horizon-start branch diverges.

[error] wafv2.e2e-logging-capture-then-teardown
  botocore.errorfactory.WAFInvalidParameterException: An error occurred (WAFInvalidParameterException) when calling the GetSampledRequests operation: Start time and end time must be strictly after current time - 3 hours
  Call: GetSampledRequests(WebAclArn=<web ACL arn>, RuleMetricName='<metric>rule', Scope='REGIONAL', TimeWindow={StartTime: an instant computed as end-3h just before the poll, EndTime: now}, MaxItems=100)
  Expected (AWS): HTTP 200 with the window narrowed to the horizon and the driven traffic reported; the check then asserts SampledRequests[0]['Action'] == 'COUNT' and proceeds to DeleteLoggingConfiguration / ListLoggingConfigurations / the WAFNonexistentItemException leg.
  Actual (emulator): the same HTTP 400 WAFInvalidParameterException on every poll iteration, so none of the later legs is reached.

Source: services/service-com-amazonaws-wafv2-awswaf-20190729/src/ops/get_sampled_requests.rs — line 137 (SAMPLING_HORIZON = 3h), lines 186-187 (WINDOW_OUTSIDE_HORIZON_MESSAGE), lines 199-203 (window_outside_horizon: `start_time <= horizon_start || end_time <= horizon_start`, i.e. the refusal keys off BOTH ends), lines 284-294 (handle short-circuits on it before resolving the web ACL), lines 215-224 (sampled_window: caps both ends at the call instant but never raises StartTime to now-3h).

Conflicting prior state, for the fixer: fixed issue 20261124T084356Z-wafv2-getsampledrequests-refuses-a-timewindow-reaching-back-past.md asked for the clamp and its fix was then undone by fixed issue 20261127T001031Z-wafv2-getsampledrequests-accepts-an-out-of-horizon-timewindow.md, which is grounded in a wire recording of the refusal. The two are only reconciled by the EndTime-only predicate described above; neither issue covers these checks now.

## Steps to Reproduce
1. Boot the emulator and point a wafv2 client at it.
2. wafv2 CreateWebACL(Name=<name>, Scope='REGIONAL', DefaultAction={Allow:{}}, Rules=[{Name:'sample-rule', Priority:1, Action:{Count:{}}, Statement:{GeoMatchStatement:{CountryCodes:['US']}}, VisibilityConfig:{SampledRequestsEnabled:true, CloudWatchMetricsEnabled:true, MetricName:'sample-rule'}}], VisibilityConfig={SampledRequestsEnabled:false, CloudWatchMetricsEnabled:false, MetricName:<metric>}); note Summary.ARN.
3. wafv2 GetSampledRequests(WebAclArn=<arn>, RuleMetricName='sample-rule', Scope='REGIONAL', MaxItems=100, TimeWindow={StartTime: now-1h, EndTime: now}) — succeeds, StartTime echoed unchanged (positive control).
4. Repeat with TimeWindow={StartTime: now-10h, EndTime: now}: AWS answers HTTP 200 with TimeWindow.StartTime ~= now-3h; the emulator answers HTTP 400 WAFInvalidParameterException 'Start time and end time must be strictly after current time - 3 hours'.
5. Repeat with TimeWindow={StartTime: now-3h, EndTime: now} computed a moment before the call: AWS accepts it (the clamp is a no-op), the emulator refuses it because the bound is strict on StartTime.
6. Confirm the refusal that must REMAIN: TimeWindow={StartTime: now-10h, EndTime: now-4h} (EndTime itself outside the horizon) must still answer HTTP 400 with that same message.
7. Or replay the behavioral checks wafv2.sampled-requests-reflects-recent-window-only and wafv2.e2e-logging-capture-then-teardown.
