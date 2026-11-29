Issue-Source: trace-sweep-divergence
Issue-Trace: batch-get-aggregates-whole-batch-refusals
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: batch-get-aggregates-whole-batch-refusals iotsitewise-batch-property-reads-max-results-cap iotsitewise-batch-property-reads-sixteen-entry-cap iotsitewise-batch-get-history-sixteen-entries-answered-seventeen-refused iotsitewise-batch-history-entry-limit-sixteen iotsitewise-list-assets-all-filter-requires-asset-model-id
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise|BatchGetAssetPropertyAggregates|4xx->4xx|$.message
Issue-Key: iotsitewise|BatchGetAssetPropertyValueHistory|4xx->4xx|$.message
Issue-Key: iotsitewise|BatchGetAssetPropertyAggregates|2xx->2xx|$.errorEntries[*]
Issue-Key: iotsitewise|ListAssets|4xx->4xx|$.message
Issue-Commit: cf822c779cbc68a1097c912336fa29a1d47743fc

# Batch and ListAssets refusals answer emulator-authored messages instead of AWS's fixed refusal text

> _Note: this issue was identified against the code base at commit `cf822c779cbc68a1097c912336fa29a1d47743fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetAssetPropertyAggregates

## Description
This issue bundles 3 distinct root causes. In all of them the emulator picks the correct HTTP status and the correct error code but emits its own prose where AWS emits a fixed message, so any client that reads, logs or branches on the message sees text AWS never produces. A fixer must close ALL THREE before submitting; each cause names its own failing fixture step.

Cause 1 of 3: the >16-entry request-limit message on the batch reads.
AWS: a batch read carrying more than 16 entries is refused whole with HTTP 400 InvalidRequestException and the message "Limit has been reached. Maximum allowed limit is 16 entries per request." - the message is entirely fixed text, with no variable part: the limit 16 is the documented per-request entry cap, not a value taken from the request (Smithy: BatchGetAssetPropertyAggregates / BatchGetAssetPropertyValueHistory input `entries` is a @required list with NO @length in the model, so the 16-entry cap and this wording are recorded behavior; InvalidRequestException is the modeled client error, httpError 400). No entry is read and no partial result is returned.
Emulator: refuses with the right status (400) and error code but the message "A request carries 1 to 16 entries, but this one carries 17." - emulator-authored prose, and parameterised on the submitted entry count, which AWS's message does not contain. The same wrong message is served by BatchGetAssetPropertyAggregates (POST /properties/batch/aggregates) and BatchGetAssetPropertyValueHistory (POST /properties/batch/history), so this is one shared request-level validation.
Why: the cap is enforced, but a client that keys on the refusal text (a very common pattern for this family, since the error code InvalidRequestException is shared by every batch validation failure) cannot recognise an over-sized batch and cannot distinguish it from any other InvalidRequestException; the count it does report is per-request detail AWS keeps out of this message.
Fix: the request-level entry-count validation shared by the BatchGetAssetProperty* handlers - emit AWS's fixed message constant instead of a formatted sentence.
Traces: batch-get-aggregates-whole-batch-refusals#task#2 (representative, BatchGetAssetPropertyAggregates; cluster also covers iotsitewise-batch-property-reads-max-results-cap#task#4 and iotsitewise-batch-property-reads-sixteen-entry-cap#task#4) and iotsitewise-batch-get-history-sixteen-entries-answered-seventeen-refused#task#6 (BatchGetAssetPropertyValueHistory; cluster also covers iotsitewise-batch-history-entry-limit-sixteen#task#2, iotsitewise-batch-property-reads-max-results-cap#task#2, iotsitewise-batch-property-reads-sixteen-entry-cap#task#2).

Cause 2 of 3: an entry naming an unbound propertyAlias is reported as a missing time series, not as a missing property.
AWS: an entry of a batch read whose propertyAlias is not associated with any asset property is refused per-entry inside errorEntries with errorCode ResourceNotFoundException and errorMessage "Property not found (Property Alias = <alias>)" - fixed text "Property not found (Property Alias = ", then the alias exactly as sent in the entry, then the closing parenthesis; the entry's own entryId is echoed and the request still answers HTTP 200 (Smithy: BatchGetAssetPropertyAggregatesErrorEntry requires errorCode/errorMessage/entryId; errorCode targets the batch error-code enum; ResourceNotFoundException is the modeled client error, httpError 404, surfaced here as a per-entry code. The message text is recorded behavior).
Emulator: answers 200 with the right entryId and the right errorCode, but errorMessage "Time Series with ID <alias> not found" - a different noun (time series rather than property), a different template, and none of AWS's parenthesised "Property Alias = " form. It leaks the internal time-series store's own wording through the batch surface.
Why: the alias-binding workflow (read before AssociateTimeSeriesToAssetProperty, read again after) is driven off exactly this message, since the per-entry surface exposes nothing else; a client that distinguishes "this alias is bound to no property" from other not-found conditions by the documented "Property not found (...)" prefix misroutes the failure.
Fix: the alias-resolution step behind the batch read handlers must raise the property-not-found error in the alias form, rather than propagating the time-series store's message.
Traces: batch-get-aggregates-whole-batch-refusals#task#1.

Cause 3 of 3: ListAssets' missing-assetModelId refusal message.
AWS: ListAssets with filter=ALL (the default) but no assetModelId is refused HTTP 400 InvalidRequestException with the fixed message "AssetModelID is required when listing ALL assets." - entirely fixed text, including the "AssetModelID" capitalisation, with no variable part (Smithy: ListAssets input filter -> ListAssetsFilter enum, assetModelId optional CustomID httpQuery; InvalidRequestException client, httpError 400; the message is recorded behavior).
Emulator: refuses with the right status and error code but the message "assetModelId is required when filtering by ALL." - emulator-authored, differing in wording and in the member's capitalisation.
Why: this is the one refusal every ListAssets caller hits while learning the API, and tools surface it verbatim; the text does not match AWS, so message-keyed handling and user-facing diagnostics diverge.
Fix: the ListAssets handler's filter/model-id validation message.
Traces: iotsitewise-list-assets-all-filter-requires-asset-model-id#task#6 (cluster also covers #task#7).

Related open issues: 20261128T073738Z-iotsitewise-batch-entry-handling-diverges-alias-not-found-text.md and 20261128T073738Z-iotsitewise-single-read-validation-and-control-plane-refusals-diverge.md describe the same emulator wording from the BEHAVIORAL corpus, but neither carries a wire replay key for these fixture steps, so neither gates a re-replay of them; this issue binds the failing wire steps. The alias strings and the entry count quoted below are that run's values - the requirement is each message's template.

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 91.7%, 19 mismatched steps of 228):

Cause 1 - fixture batch-get-aggregates-whole-batch-refusals step task#2, BatchGetAssetPropertyAggregates, expected status 400 / actual status 400; $.message: value_mismatch (expected 'Limit has been reached. Maximum allowed limit is 16 entries per request.', got 'A request carries 1 to 16 entries, but this one carries 17.'). divergence_key service=iotsitewise|BatchGetAssetPropertyAggregates|status=400->400|keys=$.message, affected_count 3. Identically on the history read: fixture iotsitewise-batch-get-history-sixteen-entries-answered-seventeen-refused step task#6, BatchGetAssetPropertyValueHistory, 400 -> 400, same expected vs actual $.message (divergence_key service=iotsitewise|BatchGetAssetPropertyValueHistory|status=400->400|keys=$.message, affected_count 4).

Cause 2 - fixture batch-get-aggregates-whole-batch-refusals step task#1, BatchGetAssetPropertyAggregates, 200 -> 200; $.errorEntries[15]: expected {'entryId': 'slot-16', 'errorCode': 'ResourceNotFoundException', 'errorMessage': 'Property not found (Property Alias = /sim2real/sim2real-probe-sw-83252570/press/temp)'}, got {'entryId': 'slot-16', 'errorCode': 'ResourceNotFoundException', 'errorMessage': 'Time Series with ID /sim2real/sim2real-probe-sw-83252570/press/temp not found'}. entryId and errorCode matched; only errorMessage diverged (the alias is that run's value; the template 'Property not found (Property Alias = <alias>)' is the requirement).

Cause 3 - fixture iotsitewise-list-assets-all-filter-requires-asset-model-id step task#6, ListAssets, 400 -> 400; $.message: value_mismatch (expected 'AssetModelID is required when listing ALL assets.', got 'assetModelId is required when filtering by ALL.'). divergence_key service=iotsitewise|ListAssets|status=400->400|keys=$.message, affected_count 2 (also #task#7).

## Steps to Reproduce
1. Create an asset model with DOUBLE measurement properties, create an asset, wait for ACTIVE.
2. Cause 1: POST /properties/batch/aggregates with 17 entries, and POST /properties/batch/history with 17 entries; both answer 400 InvalidRequestException - compare $.message with 'Limit has been reached. Maximum allowed limit is 16 entries per request.'
3. Cause 2: POST /properties/batch/aggregates with 16 entries where one entry names a propertyAlias that is associated with no asset property; the call answers 200 - inspect that entry's errorEntries[].errorMessage and compare with 'Property not found (Property Alias = <the alias as sent>)'.
4. Cause 3: GET /assets?filter=ALL with no assetModelId (and GET /assets with no query at all); compare $.message with 'AssetModelID is required when listing ALL assets.'
