Issue-Source: trace-sweep-divergence
Issue-Trace: connect-current-metric-data-request-and-filter-refusals
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connect-current-metric-data-request-and-filter-refusals connect-current-metric-data-request-validation-before-lookup connect-get-current-metric-data-invalid-parameter-refusals
Issue-Shape-Id: com.amazonaws.connect#AmazonConnectService
Issue-Key: connect|GetCurrentMetricData|4xx->4xx|$.Message
Issue-Commit: 1c972acc9afe55cfc249fdea009b3fa9822153fe

# connect GetCurrentMetricData empty-Filter refusal message omits the Routing Profile alternative

> _Note: this issue was identified against the code base at commit `1c972acc9afe55cfc249fdea009b3fa9822153fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCurrentMetricData

## Description
GetCurrentMetricData refuses a request whose Filters structure names no filtering dimension, but the refusal sentence the emulator serves is not the sentence AWS serves: it names only a queue as the thing that must be supplied, where AWS names a queue OR a routing profile.

Cause 1 of 1: the empty-Filter refusal message is re-worded (fixture connect-current-metric-data-request-and-filter-refusals, step task#2).

AWS: Smithy GetCurrentMetricData (POST /metrics/current/{InstanceId}) models Filters (shape Filters) as @required, with errors InvalidParameterException (400), InvalidRequestException (400), ResourceNotFoundException (404), InternalServiceException (500), ThrottlingException (429). Filters.Queues is documented "The GetCurrentMetricsData API in particular requires a queue when you include a Filter in your request", and Filters.RoutingProfiles is a sibling list of up to 100 routing profile IDs or ARNs. The recorded AWS response for a Filter carrying neither is HTTP 400 with the message "You must include at least one Queue or Routing ProfileId when you include a Filter in your request." That whole sentence is FIXED text for this error class — it has no variable parts interpolated from the request or from state (no instance id, queue id, member name or limit appears in it), so it must be reproduced verbatim.

Emulator: the same request is answered HTTP 400 (status matches) but with the message "You must include at least one QueueId when you include a Filter in your request." — the clause "at least one Queue or Routing ProfileId" is replaced by "at least one QueueId". The sentence names a member name ("QueueId") that is not in the model's Filters structure and drops the routing-profile half of the requirement entirely.

Why: a client that reads this refusal is told the only way to satisfy the API is to supply a queue, so a caller filtering current metrics by RoutingProfiles alone — which AWS accepts — is pushed into adding a queue filter it does not want, changing the metric result set. Tooling and tests that assert on AWS's documented sentence (log scrapers, retry/repair logic that parses the refusal to decide which filter member to populate, snapshot tests) do not match, and the wording also suggests the emulator's own validation may be gating on Queues alone rather than on "Queues or RoutingProfiles", so a routing-profile-only Filter would be refused where AWS succeeds.

Fix: the GetCurrentMetricData handler's input validation for the Filters structure — the predicate that decides a Filter is empty must accept either Queues or RoutingProfiles as satisfying it, and the refusal it raises must carry AWS's fixed sentence "You must include at least one Queue or Routing ProfileId when you include a Filter in your request." with the modeled error class and HTTP 400.

Traces: connect-current-metric-data-request-and-filter-refusals#task#2 (representative); same cluster also hit by connect-current-metric-data-request-validation-before-lookup#task#2 and connect-get-current-metric-data-invalid-parameter-refusals#task#2.

## Evidence
Divergence cluster service=connect|GetCurrentMetricData|status=400->400|keys=$.Message, verdict=mismatch, expected_status=400, actual_status=400, affected_count=3.

Expected (recorded AWS) $.Message: "You must include at least one Queue or Routing ProfileId when you include a Filter in your request."
Actual (emulator) $.Message: "You must include at least one QueueId when you include a Filter in your request."

Fixed text of the error class: the entire sentence; variable parts: none. Smithy references: GetCurrentMetricData input member Filters @required; Filters.Queues doc ("requires a queue when you include a Filter in your request"); Filters.RoutingProfiles (list, length 1..100); modeled client errors InvalidParameterException/InvalidRequestException at httpError 400.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay fixture connect-current-metric-data-request-and-filter-refusals, step task#2: POST /metrics/current/{InstanceId} (connect GetCurrentMetricData) with a Filters structure that names neither Queues nor RoutingProfiles, plus the required CurrentMetrics.
3. Read the 400 body's $.Message: the emulator returns "You must include at least one QueueId when you include a Filter in your request." where AWS returns "You must include at least one Queue or Routing ProfileId when you include a Filter in your request."
4. Same divergence reproduces on connect-current-metric-data-request-validation-before-lookup#task#2 and connect-get-current-metric-data-invalid-parameter-refusals#task#2.
