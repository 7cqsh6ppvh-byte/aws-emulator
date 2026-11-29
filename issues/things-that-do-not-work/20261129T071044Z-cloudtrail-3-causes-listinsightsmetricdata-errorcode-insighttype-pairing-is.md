Issue-Source: trace-sweep-divergence
Issue-Trace: cloudtrail-insights-metric-data-error-code-pairing
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudtrail-insights-metric-data-error-code-pairing cloudtrail-insights-metric-data-trail-name-grammar cloudtrail-lookup-events-and-public-keys
Issue-Shape-Id: com.amazonaws.cloudtrail#CloudTrail_20131101
Issue-Key: cloudtrail|ListInsightsMetricData|4xx->4xx|$.Message
Issue-Key: cloudtrail|ListInsightsMetricData|4xx->2xx|$.Message
Issue-Key: cloudtrail|ListInsightsMetricData|4xx->2xx|$.__type
Issue-Key: cloudtrail|ListInsightsMetricData|4xx->2xx|status
Issue-Key: cloudtrail|ListPublicKeys|2xx->2xx|$.PublicKeyList[*]
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# cloudtrail: 3 causes — ListInsightsMetricData ErrorCode/InsightType pairing is mis-worded and one-sided, and ListPublicKeys serves one static key ignoring the time range

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInsightsMetricData

## Description
Three net-new root causes in the CloudTrail read paths, all found by replaying the wire corpus (trace set simparity-wire-aws-v1) against the emulator. Causes 1 and 2 are the two halves of ONE modelled rule (the ErrorCode/InsightType pairing of ListInsightsMetricData) that the emulator gets wrong in two different ways; cause 3 is the ListPublicKeys key catalog.

Cause 1 of 3: ListInsightsMetricData's refusal of a missing ErrorCode uses emulator-authored wording.
AWS:      ListInsightsMetricData models `InsightType` as a required enum (Smithy: ListInsightsMetricDataRequest.InsightType -> InsightType, values ApiCallRateInsight | ApiErrorRateInsight) and `ErrorCode` as optional (ListInsightsMetricDataRequest.ErrorCode, @length 0..128, @pattern ^[\w\d\s_.,\-:\[\]]+$). The two members are coupled: ErrorCode is meaningful only for the error-rate insight. Recorded behavior: a request with InsightType=ApiErrorRateInsight and NO ErrorCode is refused with HTTP 400, `__type`/Error.Code `InvalidParameterException` (Smithy: InvalidParameterException, client error, httpError 400) and Error.Message `ErrorCode must be provided with the InsightType ApiErrorRateInsight.` Fixed text: `ErrorCode must be provided with the InsightType ` and the trailing `.`; the single variable part is the InsightType value copied from the request.
Emulator: returns the right status (400) and the right code (`InvalidParameterException`) but the message `ErrorCode is required when InsightType is ApiErrorRateInsight.` — a re-phrasing that appears nowhere in AWS (`is required when ... is` instead of `must be provided with the InsightType `).
Why:      a client or support runbook that matches on CloudTrail's documented pairing text, or that logs it for triage, sees a message no AWS tooling recognises; the two wordings also differ in grammar, so a diff-based assertion on the refusal fails even though the classification is right.
Fix:      the ListInsightsMetricData handler's input validation — emit AWS's fixed text with the request's InsightType interpolated.
Traces:   cloudtrail-insights-metric-data-error-code-pairing#task#1, cloudtrail-insights-metric-data-trail-name-grammar#task#6.

Cause 2 of 3: the other half of the same pairing rule is not enforced at all — an ErrorCode supplied with ApiCallRateInsight is accepted and served.
AWS:      recorded behavior — a request carrying `ErrorCode` together with InsightType=ApiCallRateInsight is refused with HTTP 400, `__type` `InvalidParameterException` and Error.Message `ErrorCode must be empty with the InsightType ApiCallRateInsight.` Fixed text: `ErrorCode must be empty with the InsightType ` and the trailing `.`; the single variable part is the InsightType value copied from the request. (Smithy: InsightType enum ApiCallRateInsight | ApiErrorRateInsight; InvalidParameterException is the modelled client error, httpError 400.) The rule is symmetric: ErrorCode is mandatory for ApiErrorRateInsight and forbidden for ApiCallRateInsight.
Emulator: answers HTTP 200 with a normal metric-data body and no error member at all — no `__type`, no `Message`. Only the missing-ErrorCode direction is checked (cause 1); the forbidden-ErrorCode direction is never evaluated, so the ErrorCode is silently ignored.
Why:      a caller that mis-pairs the two members believes it asked for per-error-code call-rate data and gets an unfiltered call-rate series back, with nothing in the response marking the ErrorCode as discarded. Against real CloudTrail the same call fails fast, so monitoring code validated on the emulator ships a request AWS rejects, and a 200 that should be a 400 cannot be distinguished from a legitimately empty result.
Fix:      the ListInsightsMetricData handler's input validation — evaluate BOTH directions of the ErrorCode/InsightType pairing before serving data, refusing ErrorCode-with-ApiCallRateInsight with InvalidParameterException/400 and the message template above.
Traces:   cloudtrail-insights-metric-data-error-code-pairing#task#3, cloudtrail-insights-metric-data-trail-name-grammar#task#8.

Cause 3 of 3: ListPublicKeys returns a single hard-coded public key whose validity window is independent of the requested time range.
AWS:      ListPublicKeys "Returns all public keys whose private keys were used to sign the digest files within the specified time range" (Smithy: ListPublicKeys doc; input StartTime/EndTime timestamps, output PublicKeyList of PublicKey{Value (DER/PKCS#1 blob), ValidityStartTime, ValidityEndTime, Fingerprint}; modelled errors InvalidTimeRangeException, InvalidTokenException, OperationNotPermittedException, UnsupportedOperationException, all client/400). CloudTrail rotates its per-Region digest-signing key pair, so the result is a LIST: every key whose validity period overlaps [StartTime, EndTime], each with its own ValidityStartTime/ValidityEndTime inside or straddling that window, its own Fingerprint and its own Value. Recorded behavior: the replayed request's window is answered with FOUR PublicKeyList entries whose validity periods tile the requested range (consecutive ~30-day windows, e.g. ValidityStartTime 1703797626 / ValidityEndTime 1706389626 for the newest), each with a distinct Fingerprint and Value.
Emulator: answers HTTP 200 with exactly ONE PublicKeyList entry, carrying a fixed Value/Fingerprint and a fixed validity window (ValidityStartTime 1702080000, ValidityEndTime 1704671999) that is the same whatever StartTime/EndTime the request names and does not cover the requested range; PublicKeyList[1..3] are absent. The per-key Value and Fingerprint are environment-specific material and are NOT the requirement here — the defects are the cardinality (one key regardless of range) and the validity window not being derived from the request.
Why:      digest-file validation is exactly why this operation exists: a client takes a digest file, reads the fingerprint of the key that signed it, and looks that fingerprint up in ListPublicKeys for the digest's time range. With one static key whose window ignores the request, every lookup for a window other than the hard-coded one finds no key at all, so digest validation cannot be exercised, and a client paginating or filtering by validity period sees a catalog that never changes with the range it asks for.
Fix:      the ListPublicKeys handler and its backing state — keep a rotating per-Region signing-key catalog in state and have the handler select every key whose [ValidityStartTime, ValidityEndTime] overlaps the request's [StartTime, EndTime], instead of serving one literal key.
Traces:   cloudtrail-lookup-events-and-public-keys#task#2.

No open issue covers these three. The closest open CloudTrail issue, 20261127T221030Z-cloudtrail-3-causes-listinsightsmetricdata-never-resolves-trailname-bogus, concerns ListInsightsMetricData TrailName resolution and the pagination-token messages of ListInsightsMetricData/LookupEvents — it does not touch the ErrorCode/InsightType pairing in either direction, and no open issue mentions ListPublicKeys at all.

## Evidence
Replay of trace set simparity-wire-aws-v1: 203 steps, 198 passed, 5 mismatched (3 clusters), score 97.5%.

Cause 1 — fixture cloudtrail-insights-metric-data-error-code-pairing, step task#1 (also cloudtrail-insights-metric-data-trail-name-grammar#task#6), operation ListInsightsMetricData:
  Expected: HTTP 400, $.__type 'InvalidParameterException', $.Message 'ErrorCode must be provided with the InsightType ApiErrorRateInsight.'
  Actual:   HTTP 400, $.__type 'InvalidParameterException', $.Message 'ErrorCode is required when InsightType is ApiErrorRateInsight.'
  Divergence detail: "$.Message: value_mismatch (expected 'ErrorCode must be provided with the InsightType ApiErrorRateInsight.', got 'ErrorCode is required when InsightType is ApiErrorRateInsight.')"

Cause 2 — fixture cloudtrail-insights-metric-data-error-code-pairing, step task#3 (also cloudtrail-insights-metric-data-trail-name-grammar#task#8), operation ListInsightsMetricData:
  Expected: HTTP 400, $.__type 'InvalidParameterException', $.Message 'ErrorCode must be empty with the InsightType ApiCallRateInsight.'
  Actual:   HTTP 200, no $.__type and no $.Message (a normal metric-data body)
  Divergence detail: "status: expected 400, got 200 / $.__type: missing (expected 'InvalidParameterException', got None) / $.Message: missing (expected 'ErrorCode must be empty with the InsightType ApiCallRateInsight.', got None)"

Cause 3 — fixture cloudtrail-lookup-events-and-public-keys, step task#2, operation ListPublicKeys:
  Expected: HTTP 200 with PublicKeyList[0..3] — four keys, each {Fingerprint, Value, ValidityStartTime, ValidityEndTime}, their validity windows tiling the requested range (newest 1703797626 -> 1706389626).
  Actual:   HTTP 200 with a single PublicKeyList[0] carrying a fixed Value/Fingerprint and the fixed window ValidityStartTime 1702080000 / ValidityEndTime 1704671999; PublicKeyList[1], [2] and [3] missing.
  Divergence key: service=cloudtrail|ListPublicKeys|status=200->200|keys=$.PublicKeyList[0],$.PublicKeyList[1],$.PublicKeyList[2],$.PublicKeyList[3]
  (The individual key material — Value and Fingerprint — is environment-specific and is not asserted as a requirement; the cardinality and the request-independent validity window are.)

## Steps to Reproduce
Cause 1:
1. ListInsightsMetricData(EventSource="<svc>.amazonaws.com", EventName="<Op>", InsightType="ApiErrorRateInsight") with NO ErrorCode.
2. Expect HTTP 400 / InvalidParameterException / 'ErrorCode must be provided with the InsightType ApiErrorRateInsight.'; the emulator answers 400 / InvalidParameterException / 'ErrorCode is required when InsightType is ApiErrorRateInsight.'
   (Replay: fixture cloudtrail-insights-metric-data-error-code-pairing, step task#1.)

Cause 2:
3. ListInsightsMetricData(EventSource="<svc>.amazonaws.com", EventName="<Op>", InsightType="ApiCallRateInsight", ErrorCode="<any code, e.g. AccessDenied>").
4. Expect HTTP 400 / InvalidParameterException / 'ErrorCode must be empty with the InsightType ApiCallRateInsight.'; the emulator answers HTTP 200 with a metric-data body and silently ignores ErrorCode.
   (Replay: fixture cloudtrail-insights-metric-data-error-code-pairing, step task#3.)

Cause 3:
5. ListPublicKeys(StartTime=<T-30d>, EndTime=<T>).
6. Expect a PublicKeyList containing every signing key whose [ValidityStartTime, ValidityEndTime] overlaps that window (more than one once the window spans a rotation), each with its own Fingerprint/Value.
7. Re-issue with a different, non-overlapping window. The emulator returns the same single key with the same hard-coded validity window both times.
   (Replay: fixture cloudtrail-lookup-events-and-public-keys, step task#2.)
