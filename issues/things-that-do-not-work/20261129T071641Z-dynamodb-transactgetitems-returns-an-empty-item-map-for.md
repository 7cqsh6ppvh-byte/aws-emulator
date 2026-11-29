Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-transact-get-items-list-index-and-nested-projection
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-transact-get-items-list-index-and-nested-projection dynamodb-transact-get-items-top-level-vs-cancellation-error-class dynamodb-transact-get-items-no-matching-projection-item-presence
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$.Responses[*].Item
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# DynamoDB TransactGetItems returns an empty Item map for a get that matched nothing instead of omitting Item (3 causes)

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TransactGetItems

## Description
TransactGetItems answers 200 but materializes a present-but-empty Item map in every ItemResponse whose get produced no attributes, where AWS leaves Item absent. Three replay clusters show the same fault in three shapes; all three must be closed before this issue is submitted.

AWS: Smithy: TransactGetItems.Responses targets ItemResponseList (@length 1..100) of ItemResponse; ItemResponse.Item is an OPTIONAL member documented only as 'Map of attribute data consisting of the data type and attribute value.' Because it is optional and the awsJson1_0 serializer omits absent members, an ItemResponse for a get that resolved to no attributes is serialized as the empty object {} with NO 'Item' key - which is what the recordings show (HTTP 200, Responses: [{}]). This holds both when the key matches no item and when a ProjectionExpression (including a nested/list-index path) selects nothing on the matched item.
Emulator: answers 200 with Responses[i] = {'Item': {}} - the member is always emitted, with an empty attribute map as its value.
Why: the presence of the Item key is the documented 'was there anything to return' signal for TransactGetItems. Every SDK maps an absent Item to null/None/Optional.empty and a present one to a (here empty) map, so client code of the form `if 'Item' in response['Responses'][i]` or `resp.responses().get(i).item() != null` treats a miss as a hit and then reads attributes off an empty map - a silent wrong-answer, not a cosmetic difference. Marshalling clients that round-trip the response into typed objects also see a materialized record where AWS gives them none.
Fix: the TransactGetItems response serializer / handler, which must leave ItemResponse.Item unset (rather than defaulting it to an empty map) whenever the get resolved to no attributes - both for a key that matched no item and for a projection that selected nothing.

Cause 1 of 3 - projection with a list index / nested path selects nothing: whole response body diverges, expected {'Responses': [{}]}, emulator {'Responses': [{'Item': {}}]}. Trace dynamodb-transact-get-items-list-index-and-nested-projection#task#7 (3 steps in cluster, incl. dynamodb-transact-get-items-top-level-vs-cancellation-error-class#task#8).

Cause 2 of 3 - single get with no matching projection: $.Responses[0].Item is unexpected_present (expected absent, got {}). Trace dynamodb-transact-get-items-no-matching-projection-item-presence#task#5 (2 steps in cluster).

Cause 3 of 3 - multiple gets in one transaction, each with no matching projection: BOTH $.Responses[0].Item and $.Responses[1].Item are unexpected_present, so the fault is per-element and not confined to the first response. Trace dynamodb-transact-get-items-no-matching-projection-item-presence#task#7 (1 step).

Traces: dynamodb-transact-get-items-list-index-and-nested-projection#task#7, dynamodb-transact-get-items-no-matching-projection-item-presence#task#5, dynamodb-transact-get-items-no-matching-projection-item-presence#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, 8595 steps). All three clusters are 200 -> 200 with a body-shape divergence only.

Cause 1 - fixture dynamodb-transact-get-items-list-index-and-nested-projection step task#7, TransactGetItems, expected 200 / actual 200:
  $: expected {'Responses': [{}]}
         actual {'Responses': [{'Item': {}}]}
  cluster key service=dynamodb|TransactGetItems|status=200->200|keys=$, 3 affected steps (dynamodb-transact-get-items-list-index-and-nested-projection#task#7, #task#8, dynamodb-transact-get-items-top-level-vs-cancellation-error-class#task#8).

Cause 2 - fixture dynamodb-transact-get-items-no-matching-projection-item-presence step task#5, expected 200 / actual 200:
  $.Responses[0].Item: unexpected_present (expected None, got {})
  cluster key service=dynamodb|TransactGetItems|status=200->200|keys=$.Responses[0].Item, 2 affected steps.

Cause 3 - fixture dynamodb-transact-get-items-no-matching-projection-item-presence step task#7, expected 200 / actual 200:
  $.Responses[0].Item: unexpected_present (expected None, got {})
  $.Responses[1].Item: unexpected_present (expected None, got {})
  cluster key service=dynamodb|TransactGetItems|status=200->200|keys=$.Responses[0].Item,$.Responses[1].Item, 1 affected step.

Model evidence: ItemResponse.Item is an optional member (TransactGetItems output Responses -> ItemResponseList -> ItemResponse), so AWS omits it; the emulator emits it unconditionally.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from it and replay the wire corpus (replay_wire_corpus, no arguments).
2. Cause 1: replay fixture dynamodb-transact-get-items-list-index-and-nested-projection step task#7 - TransactGetItems whose Get carries a ProjectionExpression with a nested/list-index path that selects no attribute; assert the response body is {'Responses': [{}]} with no 'Item' key.
3. Cause 2: replay fixture dynamodb-transact-get-items-no-matching-projection-item-presence step task#5 - a single Get whose projection matches nothing; assert Responses[0] has no 'Item' member.
4. Cause 3: replay fixture dynamodb-transact-get-items-no-matching-projection-item-presence step task#7 - two Gets in one transaction, both projecting nothing; assert neither Responses[0] nor Responses[1] carries 'Item'.
5. Re-replay all three fixtures/steps after the fix; all must pass.
