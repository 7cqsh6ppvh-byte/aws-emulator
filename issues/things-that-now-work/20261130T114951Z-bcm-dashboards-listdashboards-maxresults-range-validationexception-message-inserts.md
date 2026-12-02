Issue-Source: trace-sweep-divergence
Issue-Trace: bcm-dashboards-list-dashboards-max-results-above-range-rejected
Issue-Step: task#1
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bcm-dashboards-list-dashboards-max-results-above-range-rejected
Issue-Shape-Id: com.amazonaws.bcmdashboards#AWSBCMDashboardsService
Issue-Key: bcm-dashboards|ListDashboards|4xx->4xx|$.message
Issue-Commit: 4c915e7c98483b03b4f6c3ff0e014374c858ae6d

# bcm-dashboards: ListDashboards maxResults range ValidationException message inserts the rejected value AWS omits

> _Note: this issue was identified against the code base at commit `4c915e7c98483b03b4f6c3ff0e014374c858ae6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDashboards

## Description
ONE cause.

=== Cause 1 of 1: the @range constraint-violation message for ListDashboards.maxResults is rendered in the wrong template — it echoes the rejected number in a value position AWS leaves empty ===

AWS: Smithy (services/service-com-amazonaws-bcmdashboards-awsbcmdashboardsservice/smithy-model/com-amazonaws-bcmdashboards-awsbcmdashboardsservice.json) — ListDashboards.maxResults targets MaxResults, an integer with @default 20 and @range min 1 max 100; ListDashboards models ValidationException with httpError 400. A maxResults above the modeled maximum is refused at the request-validation boundary with HTTP 400 and error code ValidationException. The message follows this service's numeric-range template, which for a @range violation does NOT carry the offending value: the fixed text is "1 validation error detected: Value at '<member>' failed to satisfy constraint: Member must have value less than or equal to <max>", where the only variable parts are the member name taken from the request ('maxResults') and the limit taken from the model (100). Recorded response for this step: status 400, ValidationException, message "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100" — note there is no value between "Value" and "at". (Recorded behavior confirms the template; the model states only the @range bound and the ValidationException binding.)

Emulator: status 400 and code ValidationException are CORRECT, but the message is "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100" — the formatter splices the rejected number into a value position that this error class does not have. '101' is the request value of this one recording, not part of the template; the defect is the extra "'<value>' " segment itself, for any out-of-range maxResults.

Why: the whole message is a requirement, and clients, SDK retry/validation wrappers and test suites that compare or parse the ValidationException message read text AWS never produces, so a correctly-rejected request still looks like a different failure than it is in production. Note the emulator's formatter is wrong in BOTH directions for this service: open issue 20261022T215638Z-bcm-dashboards-dashboardname-pattern-unenforced-constraint-not-found.md (Cause 2) records that for an aggregate @length violation on CreateDashboard.widgets the emulator OMITS the value AWS does echo. That issue is behavioral, carries no wire replay key for this step and does not cover ListDashboards @range at all, so this wire divergence is filed separately; a fixer should align the two message templates together — value echoed for @length on aggregates, no value for @range on numerics.

Fix: the constraint-violation message formatter in this service's request-validation layer (the shared ValidationException renderer that builds "N validation error detected: ..." for modeled constraints), which must select the no-value template for @range violations on numeric members rather than reusing the value-echoing template. Not the ListDashboards handler: the status, code and the rejection itself are already right.

Traces: bcm-dashboards-list-dashboards-max-results-above-range-rejected#task#1 (ListDashboards, maxResults=101).

## Evidence
Fixture bcm-dashboards-list-dashboards-max-results-above-range-rejected, step task#1 (ListDashboards, maxResults above the modeled @range max of 100), verdict mismatch. Expected status 400, actual status 400 (match); error code ValidationException (match). Divergence is confined to $.message:

  Expected (AWS, numeric-@range template — fixed text with member name and limit as its only variables):
    "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"
  Actual (emulator):
    "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"

Fixed text of the template: "1 validation error detected: Value at '" ... "' failed to satisfy constraint: Member must have value less than or equal to ". Variable parts: the member name ('maxResults', from the request path of the violating member) and the bound (100, from the model's @range max). The string '101' in the emulator's message is the request's maxResults value for this one run and is not part of the AWS template.

Smithy cited: ListDashboards.maxResults -> MaxResults integer, default 20, range {min 1, max 100}; errors include ValidationException (client, httpError 400).

Replay summary for context: trace_set simparity-wire-aws-v1, 49 steps, 43 passed, 6 mismatched; the other 5 mismatches are GetDashboard clusters already owned by 20261129T183957Z-bcm-dashboards-getdashboard-returns-wrong-widget-titles-descriptions.md.

## Steps to Reproduce
1. Boot the emulator from this checkout and point a botocore/AWS SDK client at the bcm-dashboards endpoint.
2. Call ListDashboards with maxResults=101 (any value above the modeled @range max of 100; the same template applies below the min of 1 with "greater than or equal to 1").
3. Observe HTTP 400 with code ValidationException (correct) and read the message.
4. Expected AWS message: "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100". Observed: the same string with "'101' " inserted after "Value ".
5. Re-replay fixture bcm-dashboards-list-dashboards-max-results-above-range-rejected step task#1 to confirm the fix.
