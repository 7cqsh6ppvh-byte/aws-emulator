Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bcm-dashboards.list-dashboards-max-results-out-of-range-rejected
Issue-Shape-Id: com.amazonaws.bcmdashboards#AWSBCMDashboardsService
Issue-Key: bcm-dashboards.list-dashboards-max-results-out-of-range-rejected|run#4|AssertionError|assert message == (
Issue-Commit: ddbf8eedb55b141b4bb10666e68faea29f8a5fde

# bcm-dashboards: ListDashboards maxResults @range ValidationException message omits the rejected value AWS echoes

> _Note: this issue was identified against the code base at commit `ddbf8eedb55b141b4bb10666e68faea29f8a5fde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDashboards

## Description
ONE cause.

=== Cause 1 of 1: the @range constraint-violation message for ListDashboards.maxResults drops the rejected value, so it is rendered in the no-value template instead of AWS's value-echoing one ===

AWS: Smithy (services/service-com-amazonaws-bcmdashboards-awsbcmdashboardsservice/smithy-model/com-amazonaws-bcmdashboards-awsbcmdashboardsservice.json) — ListDashboards.maxResults targets MaxResults, an integer with @default 20 and @range {min 1, max 100}; ListDashboards models ValidationException with httpError 400. A maxResults outside that range is refused at the request-validation boundary with HTTP 400 and error code ValidationException. The message AWS produces for this error class carries the rejected value: the fixed text is "1 validation error detected: Value '<value>' at '<member>' failed to satisfy constraint: Member must have value less than or equal to <max>", whose variable parts are the rejected value taken from the request, the member name taken from the request ('maxResults'), and the bound taken from the model's @range max (100). Below the minimum the same template ends "Member must have value greater than or equal to <min>". The behavioral check asserts exactly this value-echoing form.

Emulator: status 400 and code ValidationException are CORRECT, but the message is rendered without the value segment: "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100" — there is nothing between "Value" and "at". The expected text for the replayed request (maxResults=101) is "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"; '101' is that request's value filling the template slot, the defect is the missing "'<value>' " slot itself, for any out-of-range maxResults.

Why: the error message is part of the contract. Clients, SDK validation/retry wrappers and test suites that compare or parse the ValidationException message read text AWS never produces, and operators lose the one piece of diagnostic information the message exists to carry — which value was rejected — so a correctly-refused request still looks like a different failure than it is in production.

Note a direct conflict with open issue 20261130T114951Z-bcm-dashboards-listdashboards-maxresults-range-validationexception-message-inserts.md: that wire issue asserts the OPPOSITE template (no value echoed) for this same ListDashboards @range violation and asks for the value segment to be removed. It carries a wire replay key only and the suite did not mark this behavioral check as owned by it, so this divergence is filed separately; the emulator's current output matches what that issue requested, so the two templates must be reconciled before either is closed. Also related: open issue 20261022T215638Z-bcm-dashboards-dashboardname-pattern-unenforced-constraint-not-found.md (Cause 2) covers an aggregate @length message on CreateDashboard.widgets and does not cover ListDashboards @range.

Fix: the constraint-violation message formatter in this service's request-validation layer (the shared ValidationException renderer that builds the "N validation error detected: ..." text for modeled constraints), which must emit the value-echoing template for @range violations on numeric members. Not the ListDashboards handler: the 400, the error code and the rejection itself are already correct.

Traces: bcm-dashboards.list-dashboards-max-results-out-of-range-rejected (ListDashboards, maxResults=101; the positive control maxResults=100 in the same check succeeds).

## Evidence
Behavioral check bcm-dashboards.list-dashboards-max-results-out-of-range-rejected, verdict mismatch.

Call: bcm.list_dashboards(maxResults=101). Error code returned: ValidationException (match). HTTP 400 (match). Divergence confined to the error Message:

  Expected (AWS, value-echoing @range template):
    "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"
  Actual (emulator), per the check's AssertionError:
    "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100"

Fixed text of the template: "1 validation error detected: Value '" ... "' at '" ... "' failed to satisfy constraint: Member must have value less than or equal to ". Variable parts: the rejected value (from the request — '101' here), the member name ('maxResults', the violating member's request path), and the bound (100, from the model's @range max). No per-run value (request id, timestamp, generated id) is involved.

Smithy cited: ListDashboards.maxResults -> MaxResults integer, default 20, range {min 1, max 100}; ListDashboards errors include ValidationException (client, httpError 400).

Positive control in the same check: ListDashboards with maxResults=100 succeeds and returns a 'dashboards' key — so only the out-of-range message text diverges.

Suite context: 28/29 behavioral checks passed; this is the only failure (bcm-dashboards 25/26).

## Steps to Reproduce
1. Boot the emulator from this checkout and point a botocore/AWS SDK client at the bcm-dashboards endpoint.
2. Call ListDashboards with maxResults=101 (any value above the modeled @range max of 100; the same template applies below the min of 1, ending "greater than or equal to 1").
3. Observe HTTP 400 with code ValidationException (correct) and read the Error.Message.
4. Expected: "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100". Observed: the same string with the "'101' " segment missing after "Value ".
5. Confirm the positive control still passes: ListDashboards with maxResults=100 returns a response containing 'dashboards'.
6. Re-replay behavioral check bcm-dashboards.list-dashboards-max-results-out-of-range-rejected to confirm the fix.
