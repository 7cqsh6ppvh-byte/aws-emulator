Issue-Source: trace-sweep-divergence
Issue-Trace: iotsitewise-batch-property-reads-max-results-cap
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iotsitewise-batch-property-reads-max-results-cap
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise|BatchGetAssetPropertyValueHistory|4xx->4xx|$.message
Issue-Key: iotsitewise|BatchGetAssetPropertyAggregates|4xx->4xx|$.message
Issue-Commit: 05dfe1b8eea30bf3c2203215bad03dcd42966d6f

# Over-cap maxResults refusals use the generic validation-framework message instead of IoT SiteWise's "Input parameter maxResults failed to satisfy constraint" form

> _Note: this issue was identified against the code base at commit `05dfe1b8eea30bf3c2203215bad03dcd42966d6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetAssetPropertyValueHistory

## Description
This issue bundles 2 distinct root causes in the IoT SiteWise batch read data plane: on both paginated batch read operations, a maxResults above the operation's documented cap is refused with the right status and error class but with a message from a generic validation framework rather than the IoT SiteWise form AWS actually returns. A fixer must close BOTH before submitting; each cause names its own fixture and step.

Cause 1 of 2: BatchGetAssetPropertyValueHistory with maxResults above 20000.
AWS: maxResults on this operation is capped at 20000 (Smithy: BatchGetAssetPropertyValueHistoryRequest.maxResults -> BatchGetAssetPropertyValueHistoryMaxResults, @range min 1 with NO max in the model; the cap is documented on the member: "The number of data points in the result set is equal to the value of maxResults. The maximum value of maxResults is 20000."). A value above it is refused whole with HTTP 400 and the modeled client error InvalidRequestException (Smithy: InvalidRequestException, errorKind client, httpError 400), whose message is the service's own single-parameter form: "Input parameter maxResults failed to satisfy constraint: Must be at most 20000.0." — recorded behavior. Fixed text: "Input parameter ", then the member name, then " failed to satisfy constraint: Must be at most ", then the cap rendered as a decimal ("20000.0"), then ".". The only variable parts are the member name and that operation's cap; the rejected value itself does NOT appear in the message.
Emulator: answers HTTP 400 InvalidRequestException with the generic AWS validation-framework message "1 validation error detected: Value '<sent value>' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 20000" — a different template entirely (error count prefix, quoted request value, "Member must have value less than or equal to" wording, no trailing period, integer rather than decimal cap).
Why: status and error code are shared by every invalid-request refusal of this operation, so a client that classifies or surfaces the failure by message text sees neither AWS's template nor its constraint phrasing; log scrapers and message-matching recovery paths keyed on "Input parameter ... failed to satisfy constraint: Must be at most ..." never fire, and the message also leaks the generic validation form on a service that does not use it.
Fix: the request-level maxResults range validation for this operation — it is currently produced by the shared generic constraint-violation message builder; it must emit the IoT SiteWise "Input parameter <member> failed to satisfy constraint: Must be at most <cap>.0." form instead.
Traces: iotsitewise-batch-property-reads-max-results-cap#task#2.

Cause 2 of 2: BatchGetAssetPropertyAggregates with maxResults above 4000.
AWS: the same rule with this operation's own cap of 4000 (Smithy: BatchGetAssetPropertyAggregatesRequest.maxResults -> BatchGetAssetPropertyAggregatesMaxResults, @range min 1, no max modeled; member doc: "The maximum value of maxResults is 4000."). A value above it is refused with HTTP 400 InvalidRequestException and the message "Input parameter maxResults failed to satisfy constraint: Must be at most 4000.0." — same fixed template as Cause 1, with this operation's cap substituted (recorded behavior).
Emulator: answers HTTP 400 InvalidRequestException with "1 validation error detected: Value '<sent value>' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 4000" — again the generic validation-framework template.
Why: same client impact as Cause 1, on the aggregates read path. It is listed as a separate cause because the cap is per-operation (4000 vs 20000), so each operation's validation has to carry its own limit into the message; fixing one does not fix the other.
Fix: the request-level maxResults range validation in the BatchGetAssetPropertyAggregates handler, same message builder change as Cause 1.
Traces: iotsitewise-batch-property-reads-max-results-cap#task#4.

Neither cause is covered by an already-open issue. Open issues 20261128T073738Z-iotsitewise-batch-entry-handling-diverges-alias-not-found-text.md and 20261130T110141Z-iotsitewise-iot-sitewise-batch-reads-per-entry-no-property.md cover other batch-read/write message and entry-uniqueness divergences (entry counts, per-entry wording, duplicate entryId) but say nothing about the maxResults range refusal or its message template.

## Evidence
Cause 1 — fixture iotsitewise-batch-property-reads-max-results-cap, step task#2, BatchGetAssetPropertyValueHistory with maxResults = 20001. Status matched (expected 400, actual 400); $.message diverged: expected 'Input parameter maxResults failed to satisfy constraint: Must be at most 20000.0.', got "1 validation error detected: Value '20001' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 20000". The '20001' in the emulator's text is the value this recording happened to send and is not part of AWS's template at all; the requirement is the fixed text 'Input parameter maxResults failed to satisfy constraint: Must be at most ' + '20000.0' + '.', where the member name is the offending input member and 20000 is this operation's documented cap.

Cause 2 — same fixture, step task#4, BatchGetAssetPropertyAggregates with maxResults = 4001. Status matched (expected 400, actual 400); $.message diverged: expected 'Input parameter maxResults failed to satisfy constraint: Must be at most 4000.0.', got "1 validation error detected: Value '4001' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 4000". Again '4001' is this run's request value; the fixed text plus this operation's cap (4000) is the requirement.

In both cases the HTTP status (400) and the error code (InvalidRequestException) are correct, so the divergence is exactly the error message template.

## Steps to Reproduce
1. Point an IoT SiteWise client at the emulator's data endpoint.
2. Cause 1: call BatchGetAssetPropertyValueHistory with any single valid entry and maxResults set to 20001 (any value > 20000). Expect HTTP 400 InvalidRequestException with message 'Input parameter maxResults failed to satisfy constraint: Must be at most 20000.0.'; the emulator instead returns the generic "1 validation error detected: Value '20001' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 20000".
3. Cause 2: call BatchGetAssetPropertyAggregates with any single valid entry and maxResults set to 4001 (any value > 4000). Expect HTTP 400 InvalidRequestException with message 'Input parameter maxResults failed to satisfy constraint: Must be at most 4000.0.'; the emulator returns the generic validation-framework message naming 4000.
4. Re-replay fixture iotsitewise-batch-property-reads-max-results-cap (steps task#2 and task#4) to confirm both messages.
