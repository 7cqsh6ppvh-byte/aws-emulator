Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-transaction-failure-class-discrimination
Issue-Step: task#14
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-transaction-failure-class-discrimination
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$.Responses[*].Item
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# dynamodb: TransactGetItems omits the empty Item map for a key that matches no item

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TransactGetItems

## Description
One net-new root cause.

Cause 1 of 1: in a successful TransactGetItems, the ItemResponse for a Get whose key matches no item is serialized without its Item member at all, where AWS serializes Item as an empty map.

AWS: Smithy TransactGetItems output Responses -> ItemResponseList, @length min 1 max 100 — one ItemResponse per TransactItems entry, positionally aligned with the request; ItemResponse.Item is documented as "Map of attribute data consisting of the data type and attribute value." Whether a miss yields an absent member or an empty map is not stated by the model, so this is recorded behavior only: the recording shows HTTP 200 with the response slot for the unmatched key present and carrying Item as an empty map ({}), not a slot with no Item member.

Emulator: HTTP 200, the Responses list is the right length and positionally aligned, but the slot for the unmatched key has no Item member at all (replay: "$.Responses[0].Item: missing (expected {}, got None)").

Why: a client reads a transactional get by indexing Responses and then touching Item. With AWS's shape, Item is always present and emptiness is what signals a miss; with the emulator's, the member is absent, so an SDK deserializes it to null/None and code that iterates or sizes Item without a null guard raises instead of recording a miss — and code that distinguishes "item absent" from "Item field absent" cannot make the distinction at all. The divergence appears only on the miss path, so it survives every happy-path test and breaks on the first transactional read of a deleted or not-yet-written key.

Fix: the TransactGetItems response serializer / its handler in the DynamoDB service crate — the branch that builds an ItemResponse for a key with no matching item must emit Item as an empty attribute map rather than leaving the member unset. Nothing about the status (200) or the length and ordering of Responses needs to change.

Traces: dynamodb-transaction-failure-class-discrimination#task#14. No open issue owns this step; the open dynamodb refusal-wording issues concern 400 message text, and 20261203T002141Z-appsync-dynamodb-8-net-new-causes-transaction-cancellationreasons.md concerns the AppSync resolver's view of a missing TransactGet slot, not the DynamoDB wire response serialized here.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout. Cluster: fixture dynamodb-transaction-failure-class-discrimination, step task#14, operation TransactGetItems, verdict mismatch, expected_status 200, actual_status 200, affected_count 1, stub_path empty, owned_by empty.

  detail: $.Responses[0].Item: missing (expected {}, got None)

Expected (AWS): 200, Responses[i] = {"Item": {}} for a Get whose key matches no item.
Actual (emulator): 200, Responses[i] = {} — the Item member is not serialized.

Everything else in the response agrees: same status, same Responses length, same positional alignment with TransactItems. The table name and key values in the fixture are per-run data; the requirement is that Item is present and empty on a miss.

## Steps to Reproduce
1. Create a table with a simple primary key and wait for ACTIVE. Do not write the key used below (or delete it first).
2. Call TransactGetItems with a single TransactItems entry: Get = {TableName: <table>, Key: <a key that matches no item>}.
3. Inspect the raw JSON response. AWS answers HTTP 200 with Responses = [{"Item": {}}]; the emulator answers HTTP 200 with Responses = [{}], i.e. no Item member.
4. Optional confirmation: mix one matching key and one non-matching key in the same TransactGetItems; the matching slot agrees, only the non-matching slot loses its Item member.
