Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-distribution-metric-data-request-validation
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-distribution-metric-data-request-validation
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|GetDistributionMetricData|4xx->2xx|$.__type
Issue-Key: lightsail|GetDistributionMetricData|4xx->2xx|$.code
Issue-Key: lightsail|GetDistributionMetricData|4xx->2xx|$.message
Issue-Key: lightsail|GetDistributionMetricData|4xx->2xx|status
Issue-Commit: 2912a45fc7e1ce75603f3846cefa0b203949f93a

# Lightsail GetDistributionMetricData accepts a period that is not a multiple of 60 instead of refusing it

> _Note: this issue was identified against the code base at commit `2912a45fc7e1ce75603f3846cefa0b203949f93a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionMetricData

## Description
Lightsail's metric-query operations require the `period` granularity to be a whole number of minutes. The emulator enforces only the modelled numeric range on `period` and has no multiple-of-60 rule, so a `period` that is inside 60..86400 but not divisible by 60 is accepted and the operation returns a successful metric result where AWS refuses the request outright. This bundle has 1 cause and it must be closed.

Cause 1 of 1: GetDistributionMetricData with a `period` inside the modelled range but not a multiple of 60.
  AWS: 400 `InvalidInputException` with `__type` = "InvalidInputException", `code` = "InvalidInputException" and `message` = "Invalid period, must be a multiple of 60." — the entire message is fixed text for this error class; it embeds no request value, no limit and no member name. Smithy: GetDistributionMetricData.period -> MetricPeriod, required, @range min 60 max 86400, documented only as "The granularity, in seconds, for the metric data points that will be returned"; errors include InvalidInputException (httpError 400). The divisibility rule and the message sentence are recorded behavior only — the model states the range but not the multiple-of-60 requirement, so this is a handler rule rather than a constraint-validator rule, and the recorded response is the authority for the status, error code and wording.
  Emulator: HTTP 200 with a normal GetDistributionMetricDataResult body. No `__type`, no `code` and no `message` are emitted at all — the request is not refused on any path, so the error is absent rather than merely misworded. (By contrast the emulator does reject a `period` outside 60..86400, which is the separate wording/type defect already open as 20261127T163509Z-lightsail-constraint-rejections-return-validationexception-instead-of-invalidinputexception.md; that issue covers the range rejections and does not cover this accepted-request case, and the metric-message bundle 20261127T163509Z-lightsail-metric-validation-errors-carry-non-aws-error.md covers unit/window wording on this same operation, not the missing divisibility check.)
  Why: a client that validates its own granularity against the service's refusal sees the request succeed and treats a non-minute-aligned period as supported. It then receives datapoints whose bucket boundaries do not correspond to any granularity AWS would ever serve, and error-path tests that assert the InvalidInputException never fire against the emulator — so the defect is invisible until the same code runs against real Lightsail, where every such call fails.
  Fix: the `period` validation in GetDistributionMetricData's handler in the lightsail service crate's operations module — the divisibility check belongs alongside the existing range check, and must raise InvalidInputException (400) with AWS's fixed sentence. The same rule applies to the sibling metric readers (bucket, instance, load balancer, relational database, container service), so place it in the shared metric-period validation rather than in this one handler.
  Traces: lightsail-distribution-metric-data-request-validation#task#4.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator booted from this checkout — 1 divergence cluster, verdict=mismatch, service=lightsail, operation=GetDistributionMetricData, divergence_key `service=lightsail|GetDistributionMetricData|status=400->200|keys=$.__type,$.code,$.message,status`, affected_count 1 (no other members).

Fixture lightsail-distribution-metric-data-request-validation, step task#4:
  status: expected 400, got 200
  $.__type: expected 'InvalidInputException', got None (missing)
  $.code:   expected 'InvalidInputException', got None (missing)
  $.message: expected 'Invalid period, must be a multiple of 60.', got None (missing)

Message anatomy: "Invalid period, must be a multiple of 60." is entirely fixed text — there are no variable parts drawn from the request or from emulator state, so it is reproducible verbatim.

Model check (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/com-amazonaws-lightsail-lightsail-20161128.json): GetDistributionMetricData input members distributionName (ResourceName, pattern ^\\w[\\w\\-]*\\w$), metricName (DistributionMetricName enum), startTime/endTime (timestamp), period (MetricPeriod, @range 60..86400), unit (MetricUnit enum), statistics (MetricStatisticList) — all required; errors AccessDeniedException(403), InvalidInputException(400), NotFoundException(404), OperationFailureException(400), ServiceException(500), UnauthenticatedException(401). Nothing in the model expresses divisibility by 60, confirming this is a handler-level rule the emulator never implements.

Adjacent steps in the same fixture show the range check does exist (task#3 rejects period 86401), so only the divisibility rule is missing.

## Steps to Reproduce
1. Clone this checkout and boot the emulator from it.
2. Replay the simparity-wire-aws-v1 wire corpus.
3. Replay fixture lightsail-distribution-metric-data-request-validation step task#4: call GetDistributionMetricData with a valid distributionName/metricName/startTime/endTime/unit/statistics and a `period` that lies inside 60..86400 but is not divisible by 60.
4. Observe HTTP 200 and a GetDistributionMetricDataResult body.
5. Expected: HTTP 400 with __type = "InvalidInputException", code = "InvalidInputException" and message = "Invalid period, must be a multiple of 60."
6. For contrast, replay task#3 of the same fixture (period 86401) to confirm the range check fires while the divisibility check does not.
