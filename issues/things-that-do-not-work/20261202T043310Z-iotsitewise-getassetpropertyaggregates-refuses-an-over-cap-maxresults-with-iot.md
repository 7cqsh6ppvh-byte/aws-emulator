Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotsitewise.get-asset-property-aggregates-rejects-max-results-above-2500
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise.get-asset-property-aggregates-rejects-max-results-above-2500|run#14|AssertionError|assert over == (
Issue-Commit: f439d4cd080f9750827e330f143f9cc4528ab9ef

# GetAssetPropertyAggregates refuses an over-cap maxResults with IoT SiteWise's single-parameter sentence instead of AWS's validation-framework report

> _Note: this issue was identified against the code base at commit `f439d4cd080f9750827e330f143f9cc4528ab9ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAssetPropertyAggregates

## Description
One net-new root cause in the IoT SiteWise single-property aggregates read.

Cause 1 of 1: GetAssetPropertyAggregates with maxResults above the documented 2500 cap is refused with the right status and error class but with the wrong message template.

AWS: Smithy (services/service-com-amazonaws-iotsitewise-awsiotsitewise/smithy-model/com-amazonaws-iotsitewise-awsiotsitewise.json): GetAssetPropertyAggregates.maxResults -> GetAssetPropertyValueAggregatesMaxResults, @httpQuery maxResults, @range min 1 with NO max in the model; the ceiling is stated only in the member documentation ("The maximum value of maxResults is 2500"). The operation models InvalidRequestException (errorKind client, httpError 400). A value above the cap is refused whole with HTTP 400 / InvalidRequestException carrying AWS's standard constraint-violation report for a range violation: "1 validation error detected: Value '<rejected value>' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 2500" — recorded behavior. Fixed text: "1 validation error detected: Value '", then "' at '", then "' failed to satisfy constraint: Member must have value less than or equal to "; no trailing period. Variable parts: the rejected value as the request sent it, the offending member name (maxResults), and this operation's cap (2500). The '2501' in the replayed example is only the value that run happened to send; it fills the template and is not part of it.

Note that for THIS operation AWS does include the rejected value in the clause and uses the "Member must have value less than or equal to <cap>" phrase — the value-free "Value at '<member>'" form that fixed issue 20261113T164603Z-iotsitewise-constraint-violation-report-serializer-interpolates-the-rejected-value.md describes applies to the enum/pattern/length members it names, not to this range refusal, and the IoT SiteWise single-parameter form ("Input parameter ... Must be at most ....0.") that open issue 20261201T160445Z-iotsitewise-over-cap-maxresults-refusals-use-the-generic-validation.md requires applies to the two BATCH reads (BatchGetAssetPropertyValueHistory cap 20000, BatchGetAssetPropertyAggregates cap 4000), not to GetAssetPropertyAggregates. Neither of those issues carries this operation or this check, so it is filed here.

Emulator: answers HTTP 400 InvalidRequestException with "Input parameter maxResults failed to satisfy constraint: Must be at most 2500.0." — the batch-read single-parameter template applied to this operation: no error-count prefix, no quoted rejected value, "Must be at most" instead of "Member must have value less than or equal to", the cap rendered as a decimal ("2500.0") rather than an integer, and a trailing period AWS does not emit.

Why: the status (400) and the error code (InvalidRequestException) are shared by every invalid-request refusal of this operation, so a client can only distinguish an over-cap page size by the message. Clients, SDK retry/recovery paths and conformance tooling that match AWS's standard "<N> validation error(s) detected: ... failed to satisfy constraint: Member must have value less than or equal to <cap>" report never fire, and a caller that parses the rejected value or the cap out of the sentence reads neither. The message also reports a decimal limit for an integer-typed member.

Fix: the request-level maxResults ceiling check in this operation's handler — it currently calls the IoT SiteWise single-parameter message builder (crate::service::validation::above_documented_maximum) that the batch reads need; GetAssetPropertyAggregates must instead emit the shared constraint-violation report with the value clause and the "Member must have value less than or equal to <cap>" phrase. The cap stays per-operation (2500 here), so the builder choice is per-operation too.

Traces: behavioral check iotsitewise.get-asset-property-aggregates-rejects-max-results-above-2500. Code: services/service-com-amazonaws-iotsitewise-awsiotsitewise/src/ops/get_asset_property_aggregates.rs lines 248-260 (the MAX_RESULTS_CEILING branch calling above_documented_maximum).

## Evidence
Behavioral check iotsitewise.get-asset-property-aggregates-rejects-max-results-above-2500 (verdict: mismatch).

The check builds an ACTIVE asset with one DOUBLE measurement, stores four readings, confirms GetAssetPropertyAggregates(maxResults=2500, resolution=1m, aggregateTypes=[AVERAGE,COUNT]) returns the expected buckets, then repeats the same request with maxResults=2501 and grades the refusal.

AssertionError at check_iotsitewise_get_asset_property_aggregates_rejects_max_results_above_2500.py line 127:
  maxResults=2501 answered ('InvalidRequestException', 'Input parameter maxResults failed to satisfy constraint: Must be at most 2500.0.')
expected:
  ('InvalidRequestException', "1 validation error detected: Value '2501' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 2500")

HTTP status (400) and error code (InvalidRequestException) agree; the divergence is exactly the error message template. Fixed text required: "1 validation error detected: Value '" + <rejected value> + "' at '" + <member name> + "' failed to satisfy constraint: Member must have value less than or equal to " + <this operation's cap>, with no trailing period. Variable: the rejected value from the request ('2501' in this run), the member name ('maxResults'), the cap (2500 for this operation).

Emulator source: services/service-com-amazonaws-iotsitewise-awsiotsitewise/src/ops/get_asset_property_aggregates.rs:253-260 returns invalid_request(crate::service::validation::above_documented_maximum(crate::state::MAX_RESULTS_PARAMETER, MAX_RESULTS_CEILING)).

## Steps to Reproduce
1. Boot the emulator from this checkout and point an IoT SiteWise client at its data endpoint.
2. CreateAssetModel with one DOUBLE measurement property, wait asset_model_active; CreateAsset from it, wait asset_active; read the property id with DescribeAsset.
3. BatchPutAssetPropertyValue a few GOOD readings inside a 3-minute window so the aggregates read has data.
4. Call GetAssetPropertyAggregates(assetId, propertyId, aggregateTypes=["AVERAGE","COUNT"], resolution="1m", startDate, endDate, maxResults=2500) — accepted, returns the buckets.
5. Repeat the identical call with maxResults=2501 (any value above 2500). Expect HTTP 400 InvalidRequestException with message "1 validation error detected: Value '2501' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 2500"; the emulator instead answers "Input parameter maxResults failed to satisfy constraint: Must be at most 2500.0."
6. Re-replay behavioral check iotsitewise.get-asset-property-aggregates-rejects-max-results-above-2500 to confirm.
