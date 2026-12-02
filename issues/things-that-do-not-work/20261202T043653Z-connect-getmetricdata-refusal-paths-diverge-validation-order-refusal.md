Issue-Source: trace-sweep-divergence
Issue-Trace: connect-get-metric-data-validation-precedes-instance-lookup
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connect-get-metric-data-validation-precedes-instance-lookup connect-historical-metric-data-request-validation get-metric-data-historical-request-refusals
Issue-Shape-Id: com.amazonaws.connect#AmazonConnectService
Issue-Key: connect|GetMetricData|4xx->4xx|$.Message
Issue-Key: connect|GetMetricData|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: connect|GetMetricData|4xx->4xx|status
Issue-Commit: 00ad914b78a6054a7e565f266ce720c1d305fdbe

# connect GetMetricData refusal paths diverge: validation order, refusal class and message wording (4 causes)

> _Note: this issue was identified against the code base at commit `00ad914b78a6054a7e565f266ce720c1d305fdbe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricData

## Description
GetMetricData (POST /metrics/historical/{InstanceId}) refuses malformed and unresolvable requests in the wrong ORDER, with the wrong refusal CLASS, and in the emulator's own words rather than Amazon Connect's. Four distinct causes, all in this one operation's pre-read validation chain and its 404 wording. 4 causes to close.

Cause 1 of 4 — the instance-not-owned 404 carries the service's generic fixed sentence instead of the account-ownership sentence.
AWS: Smithy: GetMetricData errors include ResourceNotFoundException (httpError 404), whose only member is Message. The model documents the shape only as "The specified resource was not found", so the message text is recorded behavior only: the recording shows HTTP 404 with Message "AWS account: <accountId> doesn't own instance <instanceId>". Fixed text of that sentence: "AWS account: ", " doesn't own instance ". Variable parts: the caller's AWS account id (from the signing credentials / request identity) and the InstanceId path label taken from the request. The recorded values 000000000000 and 372a261e-3fed-4caf-880b-417e2038f2f9 are one run's fill-ins, not part of the requirement.
Emulator: answers HTTP 404 (status correct) with Message "Resource not found" — the service-wide fixed sentence, which names neither the account nor the instance.
Why: a client that reads the message to tell "this instance belongs to another account / does not exist in this account" apart from "some resource inside the instance was missing" cannot do so; operator tooling and tests that assert the ownership sentence see a message with no variable part at all.
Fix: the GetMetricData handler's instance-resolution refusal — it words its 404 through the shared not-found sentence; the metrics endpoints' addressed-resource-is-an-instance refusal needs the account-ownership wording for an identifier this account does not hold.
Traces: connect-get-metric-data-validation-precedes-instance-lookup#task#1 (cluster of 4: also connect-historical-metric-data-request-validation#task#8, #task#10, get-metric-data-historical-request-refusals#task#9).

Cause 2 of 4 — the time-range refusal message names a member instead of stating the window rule.
AWS: Smithy: GetMetricDataRequest$StartTime/$EndTime are required timestamps; EndTime's doc states "The time must be specified using an interval of 5 minutes, such as 11:00, 11:05, 11:10, and must be later than the start time timestamp. The time range between the start and end time must be less than 24 hours." The refused request is answered HTTP 400; the recording's Message is the whole-sentence rule "Time range not valid. The EndTime must be after the StartTime and use a multiple of 5 minutes." — entirely fixed text with NO variable part (neither instant is quoted back).
Emulator: answers HTTP 400 with Message "Invalid parameter: EndTime" — the service's generic invalid-parameter sentence with the member name substituted.
Why: the client is told which member it got wrong but not the rule it broke, so it cannot correct the request (5-minute interval vs ordering vs range length) from the response; assertions on the documented sentence fail.
Fix: the GetMetricData handler's window validation and the sentence it raises — the window refusal must state Connect's time-range sentence rather than the generic per-member invalid-parameter text.
Traces: connect-get-metric-data-validation-precedes-instance-lookup#task#2 (cluster of 8: also connect-historical-metric-data-request-validation#task#2, #task#3, #task#4, #task#6, get-metric-data-historical-request-refusals#task#3, #task#4, #task#5).

Cause 3 of 4 — a Filter carrying no QueueId is not refused at all, so the request falls through to the instance lookup and is answered 404.
AWS: Smithy: GetMetricDataRequest$Filters is required; Filters$Queues documents "You should specify at least one queue" and the API "requires a queue when you include a Filter in your request". A request that includes a Filter with no queue is refused before the instance is resolved: HTTP 400 with Message "You must include at least one QueueId when you include a Filter in your request." — entirely fixed text, no variable part. The recording does not assert which of the two modelled 400 shapes (InvalidParameterException / InvalidRequestException) carries it, only the 400 status and the message.
Emulator: performs NO filter validation on this operation (only Groupings, HistoricalMetrics and the window are judged), so the request proceeds to instance resolution and is answered HTTP 404 with x-amzn-errortype ResourceNotFoundException and Message "Resource not found".
Why: a client sending a queue-less Filter is told the instance does not exist instead of that its filter is incomplete — a wrong status class (404 vs 400), a wrong error shape, and a message pointing at the wrong input. Retry logic keyed on not-found will loop or give up on a request that is simply malformed.
Fix: add the queue-required filter check to the GetMetricData handler's validation, raised ahead of the state read (the handler resolves the instance only after validation, so the check belongs in the same pre-read chain as the Groupings and window checks).
Traces: connect-get-metric-data-validation-precedes-instance-lookup#task#3 (cluster of 8: also connect-get-metric-data-validation-precedes-instance-lookup#task#4, connect-historical-metric-data-request-validation#task#1, #task#9, #task#11, get-metric-data-historical-request-refusals#task#1, #task#6, #task#8).

Cause 4 of 4 — a time window AWS accepts is refused 400 InvalidParameterException on EndTime, pre-empting the instance refusal the request should get.
AWS: Smithy: the only window rules the model publishes are EndTime's (5-minute interval, later than StartTime, range under 24 hours) and StartTime's ("cannot be earlier than 24 hours before the time of the request"). For this request AWS accepts the window, resolves the instance, and refuses HTTP 404 with the account-ownership Message of Cause 1 ("AWS account: <accountId> doesn't own instance <instanceId>"); recorded behavior only for the message text.
Emulator: refuses the same request HTTP 400 with x-amzn-errortype InvalidParameterException and Message "Invalid parameter: EndTime", so the instance is never resolved. Hypothesis: the emulator's window predicate is stricter than the published rules at a boundary — its range test refuses a span of exactly 24 hours and its ordering test refuses equal bounds, and no rule the model publishes bounds EndTime any other way; the replay of this step is what pins down which comparison is over-strict.
Why: a well-formed request against an instance the account does not own is reported as a bad parameter, so a client cannot tell a malformed window from a missing/foreign instance, and valid callers whose window sits on the refused boundary get a 400 where AWS serves a report.
Fix: the GetMetricData handler's window validation — bring its boundary comparisons to exactly the rules the StartTime/EndTime members publish, so an accepted window falls through to instance resolution (which must then answer Cause 1's wording).
Traces: connect-historical-metric-data-request-validation#task#5 (cluster of 1).

## Evidence
Replay of trace set simparity-wire-aws-v1 (22 fixtures, 117 steps, 70 passed) reported 4 divergence clusters, all service=connect operation=GetMetricData, none owned by an open issue and none blocked by a stub.

Cause 1 — fixture connect-get-metric-data-validation-precedes-instance-lookup step task#1, affected_count 4:
  expected status 404, actual 404
  $.Message: expected "AWS account: 000000000000 doesn't own instance 372a261e-3fed-4caf-880b-417e2038f2f9", got "Resource not found"

Cause 2 — same fixture, step task#2, affected_count 8:
  expected status 400, actual 400
  $.Message: expected 'Time range not valid. The EndTime must be after the StartTime and use a multiple of 5 minutes.', got 'Invalid parameter: EndTime'

Cause 3 — same fixture, step task#3, affected_count 8:
  status: expected 400, got 404
  $.Message: expected 'You must include at least one QueueId when you include a Filter in your request.', got 'Resource not found'
  $headers.x-amzn-errortype: expected <shaped-not-asserted>, got 'ResourceNotFoundException'

Cause 4 — fixture connect-historical-metric-data-request-validation step task#5, affected_count 1:
  status: expected 404, got 400
  $.Message: expected "AWS account: 000000000000 doesn't own instance e2ae53e6-f0d8-4f98-9f17-39a14d935347", got 'Invalid parameter: EndTime'
  $headers.x-amzn-errortype: expected <shaped-not-asserted>, got 'InvalidParameterException'

Corroborating code in the checkout: services/service-com-amazonaws-connect-amazonconnectservice/src/ops/get_metric_data.rs lines 215-275 run only groupings_refusal, historical_metrics_refusal and metric_window before the state read, then word the 404 via store.missing_instance_refusal (no filter check anywhere). services/.../src/state/refusals.rs line 67 defines RESOURCE_NOT_FOUND_MESSAGE = "Resource not found" and line 113 picks it for any identifier the store never minted; line 127 builds "Invalid parameter: {member}". services/.../src/state/historical_metrics.rs lines 165-188 are the window predicate (on_interval, end<=start, range >= 24h, start+24h < now). services/.../src/state/metric_requests.rs has filters_refusal only for the V2 filter list, not for v1 Filters$Queues.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Cause 1: replay connect-get-metric-data-validation-precedes-instance-lookup step task#1 — POST /metrics/historical/{InstanceId} for an InstanceId this account does not hold, with an otherwise valid window/filters/metrics. Observe HTTP 404 with Message "Resource not found" instead of "AWS account: <accountId> doesn't own instance <instanceId>".
3. Cause 2: replay the same fixture's step task#2 — a request whose EndTime is not on a 5-minute interval / not after StartTime. Observe 400 "Invalid parameter: EndTime" instead of 400 "Time range not valid. The EndTime must be after the StartTime and use a multiple of 5 minutes.".
4. Cause 3: replay the same fixture's step task#3 — a request including a Filter with no Queues entry. Observe 404 ResourceNotFoundException "Resource not found" instead of 400 "You must include at least one QueueId when you include a Filter in your request.".
5. Cause 4: replay connect-historical-metric-data-request-validation step task#5 — a request whose window AWS accepts against an instance the account does not own. Observe 400 InvalidParameterException "Invalid parameter: EndTime" instead of 404 with the account-ownership message.
6. Re-replay all four steps (and the other members of their clusters) after the fix; all 21 diverged steps across these clusters must pass.
