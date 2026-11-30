Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotsitewise.batch-get-asset-property-aggregates-every-entry-refused-still-answers iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-ids-and-a-17th-entry
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise.batch-get-asset-property-aggregates-every-entry-refused-still-answers|_expect_refusals#22|AssertionError|assert refused["property-only"] == ("InvalidRequestException", IDS_OR_ALIAS), (
Issue-Key: iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-ids-and-a-17th-entry|_denial#27|AssertionError|raise AssertionError(f"the request should have been refused; it returned {reply!r}")
Issue-Commit: 01d2f2174c9e7f3bfce4ff31454fa40efd1b2cea

# IoT SiteWise batch reads: per-entry "no property identified" message is emulator-authored, and BatchGetAssetPropertyValueHistory accepts a repeated entryId

> _Note: this issue was identified against the code base at commit `01d2f2174c9e7f3bfce4ff31454fa40efd1b2cea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetAssetPropertyValueHistory

## Description
This issue bundles 2 distinct root causes in the IoT SiteWise batch read data plane (BatchGetAssetPropertyAggregates, BatchGetAssetPropertyValueHistory). A fixer must close BOTH before submitting; each cause names its own failing checks.

NOTE on overlap with an already-open issue: open issue 20261128T073738Z-iotsitewise-batch-entry-handling-diverges-alias-not-found-text.md describes the same two behaviours as its Cause 2 and Cause 4, but the two checks below are NOT owned by it — the replay keys they now fail on are new (the alias-not-found and 16-entry-limit assertions those two checks used to trip on now pass, so each check runs further and trips a later assertion). They are filed here so the surviving failures are tracked; a fixer closing them should coordinate with that issue rather than treat the two as independent work.

Cause 1 of 2: a batch-read entry that identifies no property (propertyId present, assetId absent, no propertyAlias) is refused per-entry with the right code but the wrong message.
AWS: an entry of BatchGetAssetPropertyAggregates must identify its property either by assetId+propertyId or by propertyAlias (Smithy: BatchGetAssetPropertyAggregatesEntry doc — "To identify an asset property, you must specify one of the following: the assetId and propertyId ... A propertyAlias"; assetId/propertyId/propertyAlias are all optional members, so the rule is enforced at request time, not by the model). The request as a whole still answers HTTP 200 (http code 200 on the operation) and the offending entry appears in errorEntries with errorCode "InvalidRequestException" (Smithy: BatchGetAssetPropertyAggregatesErrorCode enum = ResourceNotFoundException | InvalidRequestException | AccessDeniedException) and errorMessage "[Both property ID and asset ID are required. Alternatively, an alias must be provided if the IDs are absent.]" — recorded behavior; the whole string, square brackets included, is fixed text with no variable part.
Emulator: errorCode InvalidRequestException is right, but errorMessage is "Each entry must specify either assetId and propertyId, or propertyAlias." — emulator-authored, unbracketed, a different template.
Why: the batch surface reports per-entry failures only through errorCode+errorMessage, and errorCode InvalidRequestException is shared by every entry-validation failure of the operation (inverted window, all-three identifiers, no identifiers). A client therefore has to classify these by message text; with emulator wording it cannot distinguish "entry identified nothing" from any other invalid-entry case, and message-matching recovery logic never fires.
Fix: the per-entry property-identification validation shared by the batch read handlers (the entry validator that builds errorEntries) must emit AWS's bracketed form.
Traces: iotsitewise.batch-get-asset-property-aggregates-every-entry-refused-still-answers (the sibling not-found entries in the same response matched, so only this one string diverges).

Cause 2 of 2: two entries sharing one entryId are accepted instead of refusing the whole request.
AWS: entryId identifies the entry's result within the response (Smithy: EntryId @length 1-64, pattern ^[a-zA-Z0-9_-]+$; errorEntries/successEntries/skippedEntries are all keyed by it), and ids must be unique within one request. A BatchGetAssetPropertyValueHistory request that repeats an entryId is refused WHOLE with HTTP 400 InvalidRequestException (Smithy: InvalidRequestException, client, httpError 400) and the message "Entry Id is not unique" — recorded behavior; entirely fixed text, no request values interpolated. No entry is read.
Emulator: answers HTTP 200 with errorEntries [], skippedEntries [], and two successEntries that both carry the SAME entryId, each repeating the property history. The 16-entry request cap in the same check is enforced correctly, so only the uniqueness rule is missing.
Why: the response is keyed by entryId, so a client that builds a map from entryId to result silently loses one of the colliding entries and never learns its request was malformed; code that AWS fails fast at 400 proceeds on duplicated data.
Fix: a request-level duplicate-entryId check in the batch read handlers' request validation, run before any entry is resolved, raising InvalidRequestException with AWS's text.
Traces: iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-ids-and-a-17th-entry.

## Evidence
Cause 1 — check iotsitewise.batch-get-asset-property-aggregates-every-entry-refused-still-answers, assertion in _expect_refusals: expected refused["property-only"] == ('InvalidRequestException', '[Both property ID and asset ID are required. Alternatively, an alias must be provided if the IDs are absent.]'); got ('InvalidRequestException', 'Each entry must specify either assetId and propertyId, or propertyAlias.'). The entry sent was {"entryId": "property-only", "propertyId": <the asset's property id>, "aggregateTypes": ["COUNT","MAXIMUM"], "resolution": "1m", "startDate": <minute>, "endDate": <minute+60>} — no assetId, no propertyAlias. Fixed text = the whole expected message including the leading '[' and trailing ']'; no part of it comes from the request or from state. The three sibling entries in the same response (unknown assetId, unknown propertyId, unbound alias) were graded as ResourceNotFoundException 'Property not found (...)' and passed.

Cause 2 — check iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-ids-and-a-17th-entry. Two entries with identical entryId 'probe-00' and identical assetId/propertyId/startDate/endDate. Expected: the call raises InvalidRequestException with Message 'Entry Id is not unique' (HTTP 400). Got: HTTPStatusCode 200 with {'errorEntries': [], 'skippedEntries': [], 'successEntries': [{'entryId': 'probe-00', 'assetPropertyValueHistory': [{...doubleValue 87.25...}]}, {'entryId': 'probe-00', 'assetPropertyValueHistory': [{...doubleValue 87.25...}]}]}. The entryId string, the asset/property ids, the double value and the timestamp are per-run values from the request and the seeded reading; the requirement is the 400 + code + the fixed message 'Entry Id is not unique' and that nothing is returned. The 17-entry refusal earlier in the same check (InvalidRequestException 'Limit has been reached. Maximum allowed limit is 16 entries per request.') passed.

## Steps to Reproduce
1. CreateAssetModel with one DOUBLE measurement property; wait for assetModelStatus ACTIVE. CreateAsset from it; wait for assetStatus ACTIVE; note the asset property id.
2. BatchPutAssetPropertyValue one GOOD reading for that asset property with a timestamp a few minutes in the past; poll GetAssetPropertyValueHistory until the value is readable.
3. Cause 1: call BatchGetAssetPropertyAggregates with an entry that carries entryId, propertyId, aggregateTypes, resolution, startDate, endDate but NO assetId and NO propertyAlias. Observe HTTP 200 and read that entry in errorEntries: errorCode must be InvalidRequestException and errorMessage must be '[Both property ID and asset ID are required. Alternatively, an alias must be provided if the IDs are absent.]'.
4. Cause 2: call BatchGetAssetPropertyValueHistory with two entries that are identical, including the same entryId, both naming the asset/property and a window around the ingested reading. Expect the call to fail with HTTP 400 InvalidRequestException 'Entry Id is not unique'; the emulator instead answers 200 with two successEntries sharing that entryId.
5. Change the second entry's entryId to a distinct value and re-send: both entries must then be answered in successEntries with errorEntries [].
