Issue-Source: trace-sweep-divergence
Issue-Trace: bcm-dashboards-list-dashboards-max-results-above-range-rejected
Issue-Step: task#1
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bcm-dashboards-list-dashboards-max-results-above-range-rejected
Issue-Shape-Id: com.amazonaws.bcmdashboards#AWSBCMDashboardsService
Issue-Key: bcm-dashboards|ListDashboards|4xx->4xx|$.message
Issue-Commit: c249fafccf56783fcea8ad74b91c04f39ae3b445

# bcm-dashboards: ListDashboards range ValidationException message echoes the rejected value

> _Note: this issue was identified against the code base at commit `c249fafccf56783fcea8ad74b91c04f39ae3b445`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDashboards

## Description
=== Cause 1 of 1: the @range constraint-violation message carries the rejected value, which the service's integer-range message does not ===
AWS: Smithy (services/service-com-amazonaws-bcmdashboards-awsbcmdashboardsservice/smithy-model/com-amazonaws-bcmdashboards-awsbcmdashboardsservice.json) — ListDashboards.maxResults targets MaxResults, an integer with @default 20 and @range min 1 max 100; the operation models ValidationException with @httpError 400. A maxResults above the modelled maximum is refused with HTTP 400 and error code `ValidationException`. The message for an integer @range violation on this service is, per the recording, the template "<n> validation error(s) detected: Value at '<member path>' failed to satisfy constraint: Member must have value less than or equal to <max>" — the FIXED text is "validation error detected: Value at '", "' failed to satisfy constraint: Member must have value less than or equal to "; the VARIABLE parts are the error count, the member path taken from the request ('maxResults') and the modelled bound (100). Note what is NOT in it: unlike the string/aggregate form, the integer-range form has NO "Value '<rejected value>' at" position — the rejected number is not echoed.
Emulator: status 400 and code `ValidationException` are correct, but the message is rendered with the value position filled in: "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100" instead of "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100". ('101' is this recording's request value, not part of the template — any out-of-range number reproduces the divergence.)
Why: the message is a requirement of the error class, and it is deterministic and request-derived, so clients and test suites that match or parse ValidationException text for range violations (to report which parameter was rejected) see a form the service never emits. Status and code are right, so impact is limited to message matching — hence LOW.
Fix: the constraint-violation message formatter in this service's boundary validation layer (the @range branch), which must render the integer-range form WITHOUT the "Value '<v>' at" value position while keeping the member path and the modelled bound.
Traces: bcm-dashboards-list-dashboards-max-results-above-range-rejected#task#1

Related but not the same: the open behavioral issue 20261022T215638Z-bcm-dashboards-dashboardname-pattern-unenforced-constraint-not-found (cause 2) requires the opposite of this for an AGGREGATE @length violation on CreateDashboard.widgets — there the rejected value MUST appear in the value position instead of the placeholder '21 items'. Whoever fixes the formatter must keep the two constraint kinds distinct rather than normalising both to one form.

## Evidence
Replay of trace set simparity-wire-aws-v1 (49 steps, 45 passed, 4 mismatched).
Fixture bcm-dashboards-list-dashboards-max-results-above-range-rejected, step task#1, operation ListDashboards, verdict=mismatch, expected_status 400 / actual_status 400 (status and error code match; body message differs):
  $.message: value_mismatch
    expected: "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"
    actual:   "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"
The only difference is the extra "'101' " value position; the fixed text, the member path and the bound 100 are otherwise identical.

## Steps to Reproduce
1. Boot the emulator and point a bcm-dashboards client at it.
2. Call ListDashboards with maxResults=101 (any value above the modelled @range max of 100).
3. Observe HTTP 400 with error code ValidationException (correct) whose message inserts the rejected value: "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100".
4. Expected message for the integer-range form: "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100".
5. Re-replay fixture bcm-dashboards-list-dashboards-max-results-above-range-rejected step task#1 to confirm.
